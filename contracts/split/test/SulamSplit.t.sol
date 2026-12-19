// SPDX-License-Identifier: MIT
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {SulamSplit} from "../src/SulamSplit.sol";
import {MockUSDC, NoReturnToken, FalseToken, ITransferHook} from "./mocks/MockUSDC.sol";

contract SulamSplitTest is Test {
    MockUSDC usdc;
    SulamSplit split;

    address xtls = makeAddr("xtls");
    address apernet = makeAddr("apernet");
    address operator = makeAddr("operator");
    address hostA = makeAddr("hostA");
    address hostB = makeAddr("hostB");
    address stranger = makeAddr("stranger");

    event RecipientSet(address indexed recipient, uint256 shareBps, bool donation);
    event Credited(address indexed recipient, uint256 amount);
    event Distributed(uint256 credited, uint256 carried);
    event Withdrawn(address indexed recipient, uint256 amount);

    function setUp() public {
        usdc = new MockUSDC();
        split = _deploy(address(usdc));
    }

    // Shares: xtls 1.5%, apernet 1.5%, operator 30%, hostA 33.5%, hostB 33.5%.
    function _deploy(address token) internal returns (SulamSplit) {
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _defaultShares();
        return new SulamSplit(token, d, ds, c, cs);
    }

    function _defaultShares()
        internal
        view
        returns (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs)
    {
        d = new address[](2);
        ds = new uint256[](2);
        d[0] = xtls;
        ds[0] = 150;
        d[1] = apernet;
        ds[1] = 150;
        c = new address[](3);
        cs = new uint256[](3);
        c[0] = operator;
        cs[0] = 3000;
        c[1] = hostA;
        cs[1] = 3350;
        c[2] = hostB;
        cs[2] = 3350;
    }

    function _pay(uint256 amount) internal {
        usdc.mint(address(split), amount);
    }

    // ---------------------------------------------------------------- constructor

    function test_constructor_setsEverything() public view {
        assertEq(address(split.token()), address(usdc));
        assertEq(split.donationBps(), 300);
        assertEq(split.shareOf(xtls), 150);
        assertEq(split.shareOf(hostB), 3350);
        assertEq(split.shareOf(stranger), 0);
        assertTrue(split.isDonationRecipient(xtls));
        assertTrue(split.isDonationRecipient(apernet));
        assertFalse(split.isDonationRecipient(operator));

        (address[] memory d, uint256[] memory ds) = split.donationRecipients();
        assertEq(d.length, 2);
        assertEq(d[0], xtls);
        assertEq(d[1], apernet);
        assertEq(ds[0], 150);
        assertEq(ds[1], 150);

        (address[] memory c, uint256[] memory cs) = split.contributors();
        assertEq(c.length, 3);
        assertEq(c[0], operator);
        assertEq(c[1], hostA);
        assertEq(c[2], hostB);
        assertEq(cs[0], 3000);
        assertEq(cs[1], 3350);
        assertEq(cs[2], 3350);
    }

    function test_constructor_emitsRecipients() public {
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _defaultShares();
        vm.expectEmit(true, false, false, true);
        emit RecipientSet(xtls, 150, true);
        vm.expectEmit(true, false, false, true);
        emit RecipientSet(apernet, 150, true);
        vm.expectEmit(true, false, false, true);
        emit RecipientSet(operator, 3000, false);
        vm.expectEmit(true, false, false, true);
        emit RecipientSet(hostA, 3350, false);
        vm.expectEmit(true, false, false, true);
        emit RecipientSet(hostB, 3350, false);
        new SulamSplit(address(usdc), d, ds, c, cs);
    }

    function test_constructor_acceptsDonationAboveMinimum() public {
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _defaultShares();
        ds[0] = 500; // donation 6.5%
        cs[0] = 2650;
        SulamSplit s = new SulamSplit(address(usdc), d, ds, c, cs);
        assertEq(s.donationBps(), 650);
    }

    function test_constructor_acceptsNoContributor() public {
        address[] memory d = new address[](1);
        uint256[] memory ds = new uint256[](1);
        d[0] = xtls;
        ds[0] = 10_000;
        SulamSplit s = new SulamSplit(address(usdc), d, ds, new address[](0), new uint256[](0));
        assertEq(s.donationBps(), 10_000);
    }

    function test_constructor_rejectsSumBelowWhole() public {
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _defaultShares();
        cs[0] = 2999;
        vm.expectRevert(abi.encodeWithSelector(SulamSplit.SharesNotWhole.selector, 9999));
        new SulamSplit(address(usdc), d, ds, c, cs);
    }

    function test_constructor_rejectsSumAboveWhole() public {
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _defaultShares();
        cs[0] = 3001;
        vm.expectRevert(abi.encodeWithSelector(SulamSplit.SharesNotWhole.selector, 10_001));
        new SulamSplit(address(usdc), d, ds, c, cs);
    }

    function test_constructor_rejectsShareAboveWhole() public {
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _defaultShares();
        cs[0] = 10_001;
        vm.expectRevert(abi.encodeWithSelector(SulamSplit.SharesNotWhole.selector, 10_001));
        new SulamSplit(address(usdc), d, ds, c, cs);
    }

    function test_constructor_rejectsDonationBelowThreePercent() public {
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _defaultShares();
        ds[1] = 149; // donation 2.99%
        cs[0] = 3001;
        vm.expectRevert(abi.encodeWithSelector(SulamSplit.DonationTooLow.selector, 299));
        new SulamSplit(address(usdc), d, ds, c, cs);
    }

    function test_constructor_rejectsNoDonationRecipient() public {
        (,, address[] memory c, uint256[] memory cs) = _defaultShares();
        vm.expectRevert(SulamSplit.NoDonationRecipient.selector);
        new SulamSplit(address(usdc), new address[](0), new uint256[](0), c, cs);
    }

    function test_constructor_rejectsZeroShare() public {
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _defaultShares();
        cs[1] = 0;
        cs[2] = 6700;
        vm.expectRevert(abi.encodeWithSelector(SulamSplit.ZeroShare.selector, hostA));
        new SulamSplit(address(usdc), d, ds, c, cs);
    }

    function test_constructor_rejectsZeroDonationShare() public {
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _defaultShares();
        ds[1] = 0;
        ds[0] = 300;
        vm.expectRevert(abi.encodeWithSelector(SulamSplit.ZeroShare.selector, apernet));
        new SulamSplit(address(usdc), d, ds, c, cs);
    }

    function test_constructor_rejectsDuplicateContributor() public {
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _defaultShares();
        c[2] = hostA;
        vm.expectRevert(abi.encodeWithSelector(SulamSplit.DuplicateRecipient.selector, hostA));
        new SulamSplit(address(usdc), d, ds, c, cs);
    }

    function test_constructor_rejectsDuplicateAcrossLists() public {
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _defaultShares();
        c[0] = xtls; // a maintainer can't also be a contributor
        vm.expectRevert(abi.encodeWithSelector(SulamSplit.DuplicateRecipient.selector, xtls));
        new SulamSplit(address(usdc), d, ds, c, cs);
    }

    function test_constructor_rejectsZeroRecipient() public {
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _defaultShares();
        d[1] = address(0);
        vm.expectRevert(SulamSplit.ZeroRecipient.selector);
        new SulamSplit(address(usdc), d, ds, c, cs);
    }

    function test_constructor_rejectsZeroContributor() public {
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _defaultShares();
        c[1] = address(0);
        vm.expectRevert(SulamSplit.ZeroRecipient.selector);
        new SulamSplit(address(usdc), d, ds, c, cs);
    }

    function test_constructor_rejectsTokenAsRecipient() public {
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _defaultShares();
        c[0] = address(usdc);
        vm.expectRevert(abi.encodeWithSelector(SulamSplit.ForbiddenRecipient.selector, address(usdc)));
        new SulamSplit(address(usdc), d, ds, c, cs);
    }

    function test_constructor_rejectsSelfAsRecipient() public {
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _defaultShares();
        address next = vm.computeCreateAddress(address(this), vm.getNonce(address(this)));
        c[0] = next;
        vm.expectRevert(abi.encodeWithSelector(SulamSplit.ForbiddenRecipient.selector, next));
        new SulamSplit(address(usdc), d, ds, c, cs);
    }

    function test_constructor_rejectsZeroToken() public {
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _defaultShares();
        vm.expectRevert(SulamSplit.ZeroToken.selector);
        new SulamSplit(address(0), d, ds, c, cs);
    }

    function test_constructor_rejectsTokenWithoutCode() public {
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _defaultShares();
        vm.expectRevert(SulamSplit.TokenHasNoCode.selector);
        new SulamSplit(stranger, d, ds, c, cs);
    }

    function test_constructor_rejectsLengthMismatch() public {
        (address[] memory d,, address[] memory c, uint256[] memory cs) = _defaultShares();
        vm.expectRevert(SulamSplit.LengthMismatch.selector);
        new SulamSplit(address(usdc), d, new uint256[](1), c, cs);
        (d,,, cs) = _defaultShares();
        uint256[] memory ds = new uint256[](2);
        vm.expectRevert(SulamSplit.LengthMismatch.selector);
        new SulamSplit(address(usdc), d, ds, c, new uint256[](2));
    }

    function test_constructor_rejectsTooManyRecipients() public {
        address[] memory d = new address[](1);
        uint256[] memory ds = new uint256[](1);
        d[0] = xtls;
        ds[0] = 300;
        address[] memory c = new address[](32);
        uint256[] memory cs = new uint256[](32);
        for (uint256 i; i < 32; ++i) {
            c[i] = address(uint160(0x1000 + i));
            cs[i] = 300;
        }
        vm.expectRevert(SulamSplit.TooManyRecipients.selector);
        new SulamSplit(address(usdc), d, ds, c, cs);
    }

    function test_constructor_acceptsMaxRecipients() public {
        // 1 maintainer + 31 contributors = 32 recipients.
        address[] memory d = new address[](1);
        uint256[] memory ds = new uint256[](1);
        d[0] = xtls;
        ds[0] = 700;
        address[] memory c = new address[](31);
        uint256[] memory cs = new uint256[](31);
        for (uint256 i; i < 31; ++i) {
            c[i] = address(uint160(0x1000 + i));
            cs[i] = 300;
        }
        SulamSplit s = new SulamSplit(address(usdc), d, ds, c, cs);
        usdc.mint(address(s), 1_000_000e6);
        uint256 gasBefore = gasleft();
        s.distribute();
        uint256 used = gasBefore - gasleft();
        assertLt(used, 2_000_000, "distribute over 32 recipients stays cheap");
    }

    // ---------------------------------------------------------------- distribute

    function test_distribute_byAnyone() public {
        _pay(1000e6);
        vm.prank(stranger);
        split.distribute();
        assertEq(split.owed(xtls), 15e6);
        assertEq(split.owed(apernet), 15e6);
        assertEq(split.owed(operator), 300e6);
        assertEq(split.owed(hostA), 335e6);
        assertEq(split.owed(hostB), 335e6);
        assertEq(split.totalOwed(), 1000e6);
        assertEq(split.undistributed(), 0);
    }

    function test_distribute_emitsEvents() public {
        _pay(1000e6);
        vm.expectEmit(true, false, false, true, address(split));
        emit Credited(xtls, 15e6);
        vm.expectEmit(true, false, false, true, address(split));
        emit Credited(apernet, 15e6);
        vm.expectEmit(true, false, false, true, address(split));
        emit Credited(operator, 300e6);
        vm.expectEmit(true, false, false, true, address(split));
        emit Credited(hostA, 335e6);
        vm.expectEmit(true, false, false, true, address(split));
        emit Credited(hostB, 335e6);
        vm.expectEmit(false, false, false, true, address(split));
        emit Distributed(1000e6, 0);
        split.distribute();
    }

    function test_distribute_revertsWhenNothingNew() public {
        vm.expectRevert(SulamSplit.NothingToDistribute.selector);
        split.distribute();
        _pay(100e6);
        split.distribute();
        vm.expectRevert(SulamSplit.NothingToDistribute.selector);
        split.distribute();
    }

    function test_distribute_multipleTimes() public {
        _pay(1000e6);
        split.distribute();
        _pay(500e6);
        split.distribute();
        _pay(2000e6);
        split.distribute();
        assertEq(split.owed(xtls), 52.5e6);
        assertEq(split.owed(operator), 1050e6);
        assertEq(split.owed(hostA), 1172.5e6);
        assertEq(split.totalCredited(hostA), 1172.5e6);
        assertEq(split.totalOwed(), 3500e6);
    }

    function test_distribute_onlyNewMoneyAfterWithdraw() public {
        _pay(1000e6);
        split.distribute();
        split.withdraw(hostA);
        _pay(1000e6);
        split.distribute();
        // Unwithdrawn balances are not counted again.
        assertEq(split.owed(hostA), 335e6);
        assertEq(split.owed(operator), 600e6);
        assertEq(split.totalOwed(), 2000e6 - 335e6);
    }

    // ---------------------------------------------------------------- dust

    function test_dust_carriedToNextDistribution() public {
        // 99 units: xtls/apernet get 1 each (99*150/10000 = 1.485),
        // operator 29 (29.7), hostA/hostB 33 each (33.165). Credited 97, carried 2.
        _pay(99);
        vm.expectEmit(false, false, false, true, address(split));
        emit Distributed(97, 2);
        split.distribute();
        assertEq(split.owed(xtls), 1);
        assertEq(split.owed(operator), 29);
        assertEq(split.owed(hostA), 33);
        assertEq(split.totalOwed(), 97);
        assertEq(split.undistributed(), 2);

        // The next 1 unit plus the 2 carried: 3 units, credited by the same rule.
        _pay(1);
        split.distribute();
        assertEq(split.totalOwed() + split.undistributed(), 100);
        assertEq(usdc.balanceOf(address(split)), 100);
    }

    function test_dust_tinyAmountCarriedWhole() public {
        _pay(1);
        vm.expectEmit(false, false, false, true, address(split));
        emit Distributed(0, 1);
        split.distribute();
        assertEq(split.totalOwed(), 0);
        assertEq(split.undistributed(), 1);
    }

    function test_dust_notWithdrawableByAnyone() public {
        _pay(99);
        split.distribute();
        assertEq(split.undistributed(), 2);
        vm.expectRevert(abi.encodeWithSelector(SulamSplit.NothingOwed.selector, stranger));
        split.withdraw(stranger);
        // After every recipient withdraws, only the carried remainder is left.
        split.withdraw(xtls);
        split.withdraw(apernet);
        split.withdraw(operator);
        split.withdraw(hostA);
        split.withdraw(hostB);
        assertEq(usdc.balanceOf(address(split)), 2);
        assertEq(split.undistributed(), 2);
    }

    // ---------------------------------------------------------------- withdraw

    function test_withdraw_paysRecipient() public {
        _pay(1000e6);
        split.distribute();
        vm.prank(hostA);
        split.withdraw(hostA);
        assertEq(usdc.balanceOf(hostA), 335e6);
        assertEq(split.owed(hostA), 0);
        assertEq(split.totalWithdrawn(hostA), 335e6);
        assertEq(split.totalOwed(), 665e6);
    }

    function test_withdraw_byAnyonePaysOnlyRecipient() public {
        _pay(1000e6);
        split.distribute();
        vm.prank(stranger);
        split.withdraw(xtls);
        assertEq(usdc.balanceOf(xtls), 15e6);
        assertEq(usdc.balanceOf(stranger), 0);
    }

    function test_withdraw_emitsEvent() public {
        _pay(1000e6);
        split.distribute();
        vm.expectEmit(true, false, false, true, address(split));
        emit Withdrawn(operator, 300e6);
        split.withdraw(operator);
    }

    function test_withdraw_revertsWhenNothingOwed() public {
        vm.expectRevert(abi.encodeWithSelector(SulamSplit.NothingOwed.selector, operator));
        split.withdraw(operator);
        _pay(1000e6);
        split.distribute();
        split.withdraw(operator);
        vm.expectRevert(abi.encodeWithSelector(SulamSplit.NothingOwed.selector, operator));
        split.withdraw(operator);
    }

    function test_withdraw_frozenRecipientDoesNotBlockOthers() public {
        usdc.setFrozen(hostA, true);
        _pay(1000e6);
        split.distribute();

        vm.expectRevert(abi.encodeWithSelector(SulamSplit.TransferFailed.selector, hostA, 335e6));
        split.withdraw(hostA);
        // Still owed to hostA, nothing lost.
        assertEq(split.owed(hostA), 335e6);

        split.withdraw(xtls);
        split.withdraw(apernet);
        split.withdraw(operator);
        split.withdraw(hostB);
        assertEq(usdc.balanceOf(xtls), 15e6);
        assertEq(usdc.balanceOf(apernet), 15e6);
        assertEq(usdc.balanceOf(operator), 300e6);
        assertEq(usdc.balanceOf(hostB), 335e6);

        // Later distributions still work while hostA is frozen.
        _pay(1000e6);
        split.distribute();
        assertEq(split.owed(hostA), 670e6);
        split.withdraw(operator);
        assertEq(usdc.balanceOf(operator), 600e6);

        // Once unfrozen, hostA gets everything owed.
        usdc.setFrozen(hostA, false);
        split.withdraw(hostA);
        assertEq(usdc.balanceOf(hostA), 670e6);
    }

    function test_withdraw_frozenSplitBlocksPayoutsButKeepsBalances() public {
        _pay(1000e6);
        split.distribute();
        usdc.setFrozen(address(split), true);
        vm.expectRevert(abi.encodeWithSelector(SulamSplit.TransferFailed.selector, operator, 300e6));
        split.withdraw(operator);
        assertEq(split.owed(operator), 300e6);
    }

    function test_withdraw_tokenReturningNothing() public {
        NoReturnToken t = new NoReturnToken();
        SulamSplit s = _deploy(address(t));
        t.mint(address(s), 1000e6);
        s.distribute();
        s.withdraw(operator);
        assertEq(t.balanceOf(operator), 300e6);
    }

    /// USDT on Ethereum: no return value, and a blocked recipient's
    /// transfer reverts. Its share stays owed; the others are paid in full.
    function test_withdraw_tokenReturningNothing_blockedRecipient() public {
        NoReturnToken t = new NoReturnToken();
        SulamSplit s = _deploy(address(t));
        t.mint(address(s), 1000e6);
        s.distribute();
        t.setBlocked(hostA, true);
        vm.expectRevert(abi.encodeWithSelector(SulamSplit.TransferFailed.selector, hostA, 335e6));
        s.withdraw(hostA);
        assertEq(s.owed(hostA), 335e6);
        s.withdraw(operator);
        s.withdraw(hostB);
        s.withdraw(xtls);
        s.withdraw(apernet);
        assertEq(t.balanceOf(operator), 300e6);
        assertEq(t.balanceOf(hostB), 335e6);
        assertEq(t.balanceOf(xtls), 15e6);
        assertEq(t.balanceOf(apernet), 15e6);
        assertEq(t.balanceOf(address(s)), 335e6);
        // Unblocked later: paid.
        t.setBlocked(hostA, false);
        s.withdraw(hostA);
        assertEq(t.balanceOf(hostA), 335e6);
        assertEq(s.owed(hostA), 0);
    }

    function test_withdraw_tokenReturningFalse() public {
        FalseToken t = new FalseToken();
        SulamSplit s = _deploy(address(t));
        t.mint(address(s), 1000e6);
        s.distribute();
        vm.expectRevert(abi.encodeWithSelector(SulamSplit.TransferFailed.selector, operator, 300e6));
        s.withdraw(operator);
        assertEq(s.owed(operator), 300e6);
    }

    // ---------------------------------------------------------------- reentrancy

    function test_reentrancy_blockedDuringWithdraw() public {
        Reenterer attacker = new Reenterer(split);
        usdc.setHook(address(attacker));
        _pay(1000e6);
        split.distribute();

        split.withdraw(operator);
        assertTrue(attacker.called());
        assertTrue(attacker.distributeBlocked());
        assertTrue(attacker.withdrawBlocked());

        // No double credit: the books still match the balance.
        assertEq(usdc.balanceOf(operator), 300e6);
        assertEq(split.totalOwed(), 700e6);
        assertEq(split.undistributed(), 0);
        assertEq(usdc.balanceOf(address(split)), 700e6);
    }

    // ---------------------------------------------------------------- ETH and other tokens

    function test_rejectsEth() public {
        vm.deal(stranger, 1 ether);
        vm.prank(stranger);
        (bool ok,) = address(split).call{value: 1 ether}("");
        assertFalse(ok);
        assertEq(address(split).balance, 0);
    }

    function test_otherTokenIsIgnored() public {
        MockUSDC other = new MockUSDC();
        other.mint(address(split), 1000e6);
        vm.expectRevert(SulamSplit.NothingToDistribute.selector);
        split.distribute();
        assertEq(other.balanceOf(address(split)), 1000e6);
    }

    // ---------------------------------------------------------------- code hash

    /// Every split carries the same runtime code, whatever its token and
    /// shares, so one code hash identifies them all.
    function test_codeHash_sameForEveryDeployment() public {
        address[] memory d = new address[](1);
        uint256[] memory ds = new uint256[](1);
        d[0] = stranger;
        ds[0] = 10_000;
        MockUSDC other = new MockUSDC();
        SulamSplit s = new SulamSplit(address(other), d, ds, new address[](0), new uint256[](0));
        assertEq(address(s).codehash, address(split).codehash);
        assertEq(address(split).codehash, keccak256(vm.getDeployedCode("SulamSplit.sol:SulamSplit")));
    }

    /// The code hash does not prove the storage. Other creation code can
    /// write storage and then return this same runtime code. Here it presets
    /// `totalOwed` (slot 9) and `owed[operator]` (slot 8): every revenue up
    /// to that amount reads as already owed, and goes to the operator. So a
    /// checker must prove the creation code and arguments, not only the hash
    /// (docs/design/split.md, "Proving a split").
    function test_codeHash_doesNotProveStorage() public {
        uint256 forged = 1000e6;
        bytes memory runtime = address(split).code;
        bytes32 owedSlot = keccak256(abi.encode(operator, uint256(8)));
        bytes memory prefix = abi.encodePacked(
            bytes1(0x7f),
            bytes32(forged),
            bytes2(0x6009),
            bytes1(0x55), // SSTORE(9, forged)
            bytes1(0x7f),
            bytes32(forged),
            bytes1(0x7f),
            owedSlot,
            bytes1(0x55), // SSTORE(owed[operator], forged)
            bytes1(0x7f),
            bytes32(uint256(uint160(address(usdc)))),
            bytes2(0x6000),
            bytes1(0x55) // SSTORE(0, token)
        );
        uint256 offset = prefix.length + 15;
        bytes memory initcode = abi.encodePacked(
            prefix,
            bytes1(0x61),
            uint16(runtime.length),
            bytes1(0x61),
            uint16(offset),
            bytes2(0x6000),
            bytes1(0x39), // CODECOPY
            bytes1(0x61),
            uint16(runtime.length),
            bytes2(0x6000),
            bytes1(0xf3), // RETURN
            runtime
        );
        SulamSplit fake;
        assembly {
            fake := create(0, add(initcode, 32), mload(initcode))
        }
        assertTrue(address(fake) != address(0));
        assertEq(address(fake).codehash, address(split).codehash);
        assertEq(fake.totalOwed(), forged);
        // The first 1000 USDC of revenue: nothing to distribute, all to the operator.
        usdc.mint(address(fake), forged);
        assertEq(fake.undistributed(), 0);
        fake.withdraw(operator);
        assertEq(usdc.balanceOf(operator), forged);
        assertEq(fake.owed(xtls), 0);
    }

    /// The constructor writes only the token, the shares and the recipient
    /// lists: no slot of `owed`, `totalOwed`, `totalCredited` or
    /// `totalWithdrawn`, for any address. So a split created by this exact
    /// creation code starts with nothing owed.
    function test_constructor_writesOnlyTheSharesAndToken() public {
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _defaultShares();
        vm.record();
        SulamSplit s = new SulamSplit(address(usdc), d, ds, c, cs);
        (, bytes32[] memory writes) = vm.accesses(address(s));
        assertGt(writes.length, 0);
        for (uint256 i; i < writes.length; ++i) {
            assertTrue(_constructorSlot(writes[i], d, c), "unexpected storage write");
        }
        assertEq(s.totalOwed(), 0);
        for (uint256 i; i < d.length; ++i) {
            assertEq(s.owed(d[i]), 0);
            assertEq(s.totalCredited(d[i]), 0);
        }
        for (uint256 i; i < c.length; ++i) {
            assertEq(s.owed(c[i]), 0);
            assertEq(s.totalCredited(c[i]), 0);
        }
    }

    /// Slots 0-5 (token, donationBps, the four array lengths), the four
    /// arrays' items, and `shareOf` (6) and `isDonationRecipient` (7) of a
    /// recipient.
    function _constructorSlot(bytes32 slot, address[] memory d, address[] memory c) internal pure returns (bool) {
        if (uint256(slot) <= 5) return true;
        for (uint256 a = 2; a <= 5; ++a) {
            uint256 base = uint256(keccak256(abi.encode(a)));
            uint256 n = a <= 3 ? d.length : c.length;
            if (uint256(slot) >= base && uint256(slot) < base + n) return true;
        }
        for (uint256 m = 6; m <= 7; ++m) {
            for (uint256 i; i < d.length; ++i) {
                if (slot == keccak256(abi.encode(d[i], m))) return true;
            }
            for (uint256 i; i < c.length; ++i) {
                if (slot == keccak256(abi.encode(c[i], m))) return true;
            }
        }
        return false;
    }

    // ---------------------------------------------------------------- fuzz

    /// Several payments, each followed by a distribution: every recipient is
    /// credited floor(amount * share / 10000) of each, nothing is created or
    /// lost, and the carried remainder stays below the number of recipients.
    function testFuzz_distributionSums(uint96[5] memory payments) public {
        address[5] memory rs = [xtls, apernet, operator, hostA, hostB];
        uint256[5] memory expected;
        uint256 paid;
        for (uint256 k; k < payments.length; ++k) {
            uint256 amount = payments[k];
            _pay(amount);
            paid += amount;
            uint256 pool = split.undistributed();
            if (pool == 0) continue;
            split.distribute();
            for (uint256 i; i < 5; ++i) {
                expected[i] += pool * split.shareOf(rs[i]) / 10_000;
            }
            assertLt(split.undistributed(), 5);
        }
        uint256 sum;
        for (uint256 i; i < 5; ++i) {
            assertEq(split.owed(rs[i]), expected[i]);
            sum += expected[i];
        }
        assertEq(split.totalOwed(), sum);
        assertEq(sum + split.undistributed(), paid);
        assertEq(usdc.balanceOf(address(split)), paid);
    }

    /// Random valid shares: the constructor accepts them and a distribution
    /// never credits more than it received.
    function testFuzz_randomShares(uint256 seed, uint8 nContrib, uint96 amount, uint16 donation) public {
        nContrib = uint8(bound(nContrib, 1, 20));
        uint256 don = bound(donation, 300, 10_000 - nContrib);
        address[] memory d = new address[](2);
        uint256[] memory ds = new uint256[](2);
        d[0] = xtls;
        d[1] = apernet;
        ds[0] = don / 2;
        ds[1] = don - don / 2;
        address[] memory c = new address[](nContrib);
        uint256[] memory cs = new uint256[](nContrib);
        uint256 left = 10_000 - don;
        for (uint256 i; i < nContrib; ++i) {
            c[i] = address(uint160(0x1000 + i));
            uint256 maxShare = left - (nContrib - 1 - i);
            cs[i] = i == nContrib - 1 ? left : bound(uint256(keccak256(abi.encode(seed, i))), 1, maxShare);
            left -= cs[i];
        }
        SulamSplit s = new SulamSplit(address(usdc), d, ds, c, cs);
        assertEq(s.donationBps(), don);

        usdc.mint(address(s), amount);
        if (amount == 0) return;
        s.distribute();
        assertLe(s.totalOwed(), amount);
        assertEq(s.totalOwed() + s.undistributed(), amount);
        assertLt(s.undistributed(), 2 + uint256(nContrib));
        uint256 donated = s.owed(xtls) + s.owed(apernet);
        assertGe(donated + 2, uint256(amount) * 300 / 10_000);
    }
}

/// Calls the split back from inside a token transfer.
contract Reenterer is ITransferHook {
    SulamSplit immutable split;
    bool public called;
    bool public distributeBlocked;
    bool public withdrawBlocked;

    constructor(SulamSplit split_) {
        split = split_;
    }

    function onTransfer(address, address, uint256) external {
        if (called) return;
        called = true;
        try split.distribute() {}
        catch (bytes memory err) {
            distributeBlocked = bytes4(err) == SulamSplit.Reentrancy.selector;
        }
        try split.withdraw(address(0xdead)) {}
        catch (bytes memory err) {
            withdrawBlocked = bytes4(err) == SulamSplit.Reentrancy.selector;
        }
    }
}
