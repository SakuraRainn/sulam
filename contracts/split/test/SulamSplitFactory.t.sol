// SPDX-License-Identifier: MIT
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {SulamSplit} from "../src/SulamSplit.sol";
import {SulamSplitFactory} from "../src/SulamSplitFactory.sol";
import {MockUSDC} from "./mocks/MockUSDC.sol";

/// Tests of SulamSplitFactory (docs/design/split-factory.md). The CREATE2
/// address is computed here from the checked-in creation code of
/// server/installer/assets, never from `type(SulamSplit)`, so a factory that
/// deployed other bytes would give another address and fail.
contract SulamSplitFactoryTest is Test {
    /// The code hash of contracts/split/README.md, "Code hash".
    bytes32 internal constant CODE_HASH = 0xcd264560e0f828f81b48c1c589f31c5d1c5925ba132b3612b9a15d404caddaab;

    /// The deterministic CREATE2 deployer, on every chain the release names.
    address internal constant DEPLOYER = 0x4e59b44847b379578588920cA78FbF26c0B4956C;
    /// Its runtime code: Arachnid's deterministic-deployment-proxy
    /// (github.com/Arachnid/deterministic-deployment-proxy, README.md and
    /// source/deterministic-deployment-proxy.yul; the deployment
    /// transaction's data less its 14-byte constructor). The same bytes are
    /// in Eravon v0.1.5, base/eravon-standard/test/EravonBase.sol,
    /// DEPLOYER_CODE.
    bytes internal constant DEPLOYER_CODE =
        hex"7fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffe03601600081602082378035828234f58015156039578182fd5b8082525050506014600cf3";

    string internal constant ASSETS = "../../server/installer/assets/";

    event SplitCreated(address indexed split, address indexed token, bytes32 salt);

    SulamSplitFactory factory;
    MockUSDC usdc;
    bytes splitInitcode;

    address xtls = makeAddr("xtls");
    address apernet = makeAddr("apernet");
    address operator = makeAddr("operator");
    address hostA = makeAddr("hostA");
    address hostB = makeAddr("hostB");
    address hostC = makeAddr("hostC");

    function setUp() public {
        factory = new SulamSplitFactory();
        usdc = new MockUSDC();
        splitInitcode = _asset("sulam-split.initcode.hex");
    }

    function _asset(string memory name) internal view returns (bytes memory) {
        return vm.parseBytes(vm.readFile(string.concat(ASSETS, name)));
    }

    /// 1 donation recipient + 1 contributor.
    function _small()
        internal
        view
        returns (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs)
    {
        d = new address[](1);
        ds = new uint256[](1);
        c = new address[](1);
        cs = new uint256[](1);
        (d[0], ds[0]) = (xtls, 300);
        (c[0], cs[0]) = (operator, 9700);
    }

    /// 2 donation recipients + 4 contributors.
    function _large()
        internal
        view
        returns (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs)
    {
        d = new address[](2);
        ds = new uint256[](2);
        c = new address[](4);
        cs = new uint256[](4);
        (d[0], ds[0]) = (xtls, 200);
        (d[1], ds[1]) = (apernet, 100);
        (c[0], cs[0]) = (operator, 3700);
        (c[1], cs[1]) = (hostA, 2000);
        (c[2], cs[2]) = (hostB, 2000);
        (c[3], cs[3]) = (hostC, 2000);
    }

    /// The CREATE2 address of the checked-in creation code with these
    /// arguments, deployed by `deployer` (docs/design/split-factory.md,
    /// "Proving a split made by the factory").
    function _create2(
        address deployer,
        address token,
        address[] memory d,
        uint256[] memory ds,
        address[] memory c,
        uint256[] memory cs
    ) internal view returns (address) {
        bytes memory args = abi.encode(token, d, ds, c, cs);
        bytes32 initHash = keccak256(bytes.concat(splitInitcode, args));
        return address(uint160(uint256(keccak256(abi.encodePacked(hex"ff", deployer, keccak256(args), initHash)))));
    }

    /// The proof of a split from the chain alone: read its getters, encode
    /// them again, recompute the address from `deployer`.
    function _proved(address deployer, address split) internal view returns (bool) {
        if (split.codehash != CODE_HASH) return false;
        SulamSplit s = SulamSplit(split);
        (address[] memory d, uint256[] memory ds) = s.donationRecipients();
        (address[] memory c, uint256[] memory cs) = s.contributors();
        return _create2(deployer, address(s.token()), d, ds, c, cs) == split;
    }

    // ------------------------------------------------------------ code

    /// SulamSplit is the released one: its runtime hash, and the creation
    /// and runtime code the installer carries.
    function test_splitCodeIsTheReleasedOne() public view {
        assertEq(keccak256(type(SulamSplit).runtimeCode), CODE_HASH);
        assertEq(type(SulamSplit).creationCode, splitInitcode);
        assertEq(type(SulamSplit).runtimeCode, _asset("sulam-split.runtime.hex"));
    }

    /// The factory's creation and runtime code are the checked-in assets.
    function test_factoryCodeIsTheCheckedInOne() public view {
        assertEq(type(SulamSplitFactory).creationCode, _asset("sulam-split-factory.initcode.hex"));
        assertEq(address(factory).code, _asset("sulam-split-factory.runtime.hex"));
    }

    /// The factory deploys exactly the checked-in creation code: CREATE2
    /// binds the address to keccak256(creation code ++ arguments), and the
    /// address the factory returns is the one computed from the asset.
    function test_create_deploysTheCheckedInCreationCode() public {
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _large();
        address split = factory.create(address(usdc), d, ds, c, cs);
        assertEq(split, _create2(address(factory), address(usdc), d, ds, c, cs));
        assertEq(split.codehash, CODE_HASH);
    }

    // ------------------------------------------------------------ address

    function test_predict_equalsCreateEqualsFormula() public {
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _small();
        address predicted = factory.predict(address(usdc), d, ds, c, cs);
        assertEq(predicted.code.length, 0);
        address split = factory.create(address(usdc), d, ds, c, cs);
        assertEq(split, predicted);
        assertEq(split, _create2(address(factory), address(usdc), d, ds, c, cs));
        // predict still gives it once the split exists.
        assertEq(factory.predict(address(usdc), d, ds, c, cs), split);
    }

    /// Any valid set of 1–31 contributors with 1 or 2 donation recipients.
    function testFuzz_predict_equalsCreateEqualsFormula(uint256 seed, address sender) public {
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _random(seed);
        address predicted = factory.predict(address(usdc), d, ds, c, cs);
        vm.prank(sender);
        address split = factory.create(address(usdc), d, ds, c, cs);
        assertEq(split, predicted);
        assertEq(split, _create2(address(factory), address(usdc), d, ds, c, cs));
        assertTrue(_proved(address(factory), split));
    }

    /// The same arguments give the same address, whoever calls.
    function testFuzz_sameArgumentsSameAddress(address a, address b) public {
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _large();
        vm.prank(a);
        address pa = factory.predict(address(usdc), d, ds, c, cs);
        vm.prank(b);
        address pb = factory.predict(address(usdc), d, ds, c, cs);
        assertEq(pa, pb);
        uint256 snap = vm.snapshotState();
        vm.prank(a);
        address sa = factory.create(address(usdc), d, ds, c, cs);
        vm.revertToState(snap);
        vm.prank(b);
        address sb = factory.create(address(usdc), d, ds, c, cs);
        assertEq(sa, sb);
        assertEq(sa, pa);
    }

    /// Moving shares between two contributors, swapping two recipients,
    /// changing one address or the token gives another address.
    function testFuzz_differentArgumentsDifferentAddress(uint256 move, address other) public view {
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _large();
        address base = factory.predict(address(usdc), d, ds, c, cs);

        move = bound(move, 1, cs[0] - 1);
        cs[0] -= move;
        cs[1] += move;
        assertNotEq(factory.predict(address(usdc), d, ds, c, cs), base, "shares");
        cs[0] += move;
        cs[1] -= move;

        (c[1], c[2]) = (c[2], c[1]);
        assertNotEq(factory.predict(address(usdc), d, ds, c, cs), base, "order");
        (c[1], c[2]) = (c[2], c[1]);

        vm.assume(other != c[3]);
        address was = c[3];
        c[3] = other;
        assertNotEq(factory.predict(address(usdc), d, ds, c, cs), base, "recipient");
        c[3] = was;

        // A donation recipient moved to the contributors, same shares.
        address[] memory d1 = new address[](1);
        uint256[] memory ds1 = new uint256[](1);
        (d1[0], ds1[0]) = (d[0], ds[0]);
        address[] memory c5 = new address[](5);
        uint256[] memory cs5 = new uint256[](5);
        (c5[0], cs5[0]) = (d[1], ds[1]);
        for (uint256 i; i < 4; ++i) {
            (c5[i + 1], cs5[i + 1]) = (c[i], cs[i]);
        }
        assertNotEq(factory.predict(address(usdc), d1, ds1, c5, cs5), base, "kind");

        vm.assume(other != address(usdc));
        assertNotEq(factory.predict(other, d, ds, c, cs), base, "token");
        assertEq(factory.predict(address(usdc), d, ds, c, cs), base, "unchanged");
    }

    /// Two random recipient sets: if their arguments differ, so do their
    /// addresses.
    function testFuzz_randomSetsDifferentAddresses(uint256 s1, uint256 s2) public view {
        (address[] memory d1, uint256[] memory ds1, address[] memory c1, uint256[] memory cs1) = _random(s1);
        (address[] memory d2, uint256[] memory ds2, address[] memory c2, uint256[] memory cs2) = _random(s2);
        bool same = keccak256(abi.encode(d1, ds1, c1, cs1)) == keccak256(abi.encode(d2, ds2, c2, cs2));
        address p1 = factory.predict(address(usdc), d1, ds1, c1, cs1);
        address p2 = factory.predict(address(usdc), d2, ds2, c2, cs2);
        assertEq(p1 == p2, same);
    }

    // ------------------------------------------------------------ the split made

    function test_create_splitHasTheArgumentsAndTheCodeHash() public {
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _large();
        SulamSplit split = SulamSplit(factory.create(address(usdc), d, ds, c, cs));
        assertEq(address(split).codehash, CODE_HASH);
        assertEq(address(split.token()), address(usdc));
        assertEq(split.donationBps(), 300);
        (address[] memory gd, uint256[] memory gds) = split.donationRecipients();
        (address[] memory gc, uint256[] memory gcs) = split.contributors();
        assertEq(gd, d);
        assertEq(gds, ds);
        assertEq(gc, c);
        assertEq(gcs, cs);
        assertTrue(split.isDonationRecipient(apernet));
        assertFalse(split.isDonationRecipient(hostC));
        assertEq(split.shareOf(operator), 3700);
        assertTrue(_proved(address(factory), address(split)));
    }

    /// A new split owes nothing to anyone.
    function test_create_startsWithNothingOwed() public {
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _large();
        SulamSplit split = SulamSplit(factory.create(address(usdc), d, ds, c, cs));
        assertEq(split.totalOwed(), 0);
        assertEq(split.undistributed(), 0);
        for (uint256 i; i < d.length; ++i) {
            assertEq(split.owed(d[i]), 0);
            assertEq(split.totalCredited(d[i]), 0);
            assertEq(split.totalWithdrawn(d[i]), 0);
        }
        for (uint256 i; i < c.length; ++i) {
            assertEq(split.owed(c[i]), 0);
            assertEq(split.totalCredited(c[i]), 0);
            assertEq(split.totalWithdrawn(c[i]), 0);
        }
    }

    /// The factory's split and a directly deployed one with the same
    /// arguments pay the same.
    function testFuzz_sameAsDirectDeployment(uint256 first, uint256 second) public {
        first = bound(first, 1e4, 1e15);
        second = bound(second, 0, 1e15);
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _large();
        SulamSplit viaFactory = SulamSplit(factory.create(address(usdc), d, ds, c, cs));
        SulamSplit direct = new SulamSplit(address(usdc), d, ds, c, cs);
        assertEq(address(viaFactory).code, address(direct).code);

        address[] memory all = new address[](6);
        (all[0], all[1]) = (d[0], d[1]);
        for (uint256 i; i < 4; ++i) {
            all[i + 2] = c[i];
        }
        SulamSplit[2] memory splits = [viaFactory, direct];
        for (uint256 k; k < 2; ++k) {
            usdc.mint(address(splits[k]), first);
            splits[k].distribute();
            splits[k].withdraw(operator);
            if (second > 0) {
                usdc.mint(address(splits[k]), second);
                splits[k].distribute();
            }
        }
        for (uint256 i; i < all.length; ++i) {
            assertEq(viaFactory.owed(all[i]), direct.owed(all[i]), "owed");
            assertEq(viaFactory.totalCredited(all[i]), direct.totalCredited(all[i]), "credited");
        }
        assertEq(viaFactory.totalOwed(), direct.totalOwed());
        assertEq(viaFactory.undistributed(), direct.undistributed());
        assertEq(usdc.balanceOf(address(viaFactory)), usdc.balanceOf(address(direct)));

        uint256 before = usdc.balanceOf(hostA);
        uint256 owedA = viaFactory.owed(hostA);
        viaFactory.withdraw(hostA);
        assertEq(usdc.balanceOf(hostA) - before, owedA);
        direct.withdraw(hostA);
        assertEq(usdc.balanceOf(hostA) - before, 2 * owedA);
    }

    // ------------------------------------------------------------ events and errors

    function test_create_emitsSplitCreated() public {
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _small();
        address predicted = factory.predict(address(usdc), d, ds, c, cs);
        bytes32 salt = keccak256(abi.encode(address(usdc), d, ds, c, cs));
        vm.expectEmit(true, true, true, true, address(factory));
        emit SplitCreated(predicted, address(usdc), salt);
        factory.create(address(usdc), d, ds, c, cs);
    }

    function test_create_secondTimeReverts() public {
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _small();
        address split = factory.create(address(usdc), d, ds, c, cs);
        vm.expectRevert(abi.encodeWithSelector(SulamSplitFactory.SplitExists.selector, split));
        factory.create(address(usdc), d, ds, c, cs);
    }

    function test_create_badSharesRevertWithSplitErrors() public {
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _small();

        cs[0] = 9699;
        vm.expectRevert(abi.encodeWithSelector(SulamSplit.SharesNotWhole.selector, 9999));
        factory.create(address(usdc), d, ds, c, cs);
        cs[0] = 9700;

        ds[0] = 299;
        cs[0] = 9701;
        vm.expectRevert(abi.encodeWithSelector(SulamSplit.DonationTooLow.selector, 299));
        factory.create(address(usdc), d, ds, c, cs);
        ds[0] = 300;
        cs[0] = 9700;

        address[] memory none = new address[](0);
        uint256[] memory noShares = new uint256[](0);
        vm.expectRevert(SulamSplit.NoDonationRecipient.selector);
        factory.create(address(usdc), none, noShares, c, cs);

        vm.expectRevert(SulamSplit.LengthMismatch.selector);
        factory.create(address(usdc), d, noShares, c, cs);
        vm.expectRevert(SulamSplit.LengthMismatch.selector);
        factory.create(address(usdc), d, ds, c, noShares);

        vm.expectRevert(SulamSplit.ZeroToken.selector);
        factory.create(address(0), d, ds, c, cs);
        vm.expectRevert(SulamSplit.TokenHasNoCode.selector);
        factory.create(makeAddr("eoa"), d, ds, c, cs);

        cs[0] = 0;
        vm.expectRevert(abi.encodeWithSelector(SulamSplit.ZeroShare.selector, operator));
        factory.create(address(usdc), d, ds, c, cs);
        cs[0] = 9700;

        c[0] = xtls;
        vm.expectRevert(abi.encodeWithSelector(SulamSplit.DuplicateRecipient.selector, xtls));
        factory.create(address(usdc), d, ds, c, cs);

        c[0] = address(usdc);
        vm.expectRevert(abi.encodeWithSelector(SulamSplit.ForbiddenRecipient.selector, address(usdc)));
        factory.create(address(usdc), d, ds, c, cs);

        // Nothing was created by the failed calls.
        c[0] = operator;
        assertEq(factory.predict(address(usdc), d, ds, c, cs).code.length, 0);
    }

    /// A failed `create` leaves the address free: the right arguments then
    /// still create the split.
    function test_create_afterAFailureStillWorks() public {
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _small();
        vm.expectRevert(SulamSplit.ZeroToken.selector);
        factory.create(address(0), d, ds, c, cs);
        address split = factory.create(address(usdc), d, ds, c, cs);
        assertEq(split.codehash, CODE_HASH);
    }

    // ------------------------------------------------------------ no ETH

    function test_refusesEth() public {
        vm.deal(address(this), 1 ether);
        (bool ok,) = address(factory).call{value: 1}("");
        assertFalse(ok, "plain transfer");
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _small();
        (ok,) = address(factory).call{value: 1}(abi.encodeCall(SulamSplitFactory.create, (address(usdc), d, ds, c, cs)));
        assertFalse(ok, "create with value");
        (ok,) = address(factory).call{value: 1}(hex"deadbeef");
        assertFalse(ok, "unknown function");
        assertEq(address(factory).balance, 0);
        factory.create(address(usdc), d, ds, c, cs);
        assertEq(address(factory).balance, 0);
    }

    // ------------------------------------------------------------ deployment

    /// The factory deployed through the deterministic deployer with salt 0
    /// is at the address in server/installer/assets/sulam-split-factory.address,
    /// with the checked-in runtime code, and its splits are proved from it.
    function test_deployedThroughDeterministicDeployer() public {
        vm.etch(DEPLOYER, DEPLOYER_CODE);
        bytes memory initcode = _asset("sulam-split-factory.initcode.hex");
        (bool ok, bytes memory ret) = DEPLOYER.call(bytes.concat(bytes32(0), initcode));
        assertTrue(ok);
        assertEq(ret.length, 20);
        address deployed = address(bytes20(ret));

        address recorded = vm.parseAddress(vm.readLine(string.concat(ASSETS, "sulam-split-factory.address")));
        assertEq(deployed, recorded);
        assertEq(deployed, vm.computeCreate2Address(bytes32(0), keccak256(initcode), DEPLOYER));
        assertEq(deployed.code, _asset("sulam-split-factory.runtime.hex"));
        // The file is the checksummed address and one newline.
        assertEq(vm.readFile(string.concat(ASSETS, "sulam-split-factory.address")), string.concat(vm.toString(recorded), "\n"));

        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _small();
        address split = SulamSplitFactory(deployed).create(address(usdc), d, ds, c, cs);
        assertEq(split, _create2(recorded, address(usdc), d, ds, c, cs));
        assertTrue(_proved(recorded, split));
        assertFalse(_proved(address(factory), split));
    }

    // ------------------------------------------------------------ gas

    /// Gas of the factory's deployment and of `create` (forge test --gas-report).
    function test_gas_create_1donation_1contributor() public {
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _small();
        uint256 g = gasleft();
        factory.create(address(usdc), d, ds, c, cs);
        emit log_named_uint("create 1+1", g - gasleft());
    }

    function test_gas_deployThroughDeterministicDeployer() public {
        vm.etch(DEPLOYER, DEPLOYER_CODE);
        bytes memory data = bytes.concat(bytes32(0), _asset("sulam-split-factory.initcode.hex"));
        uint256 g = gasleft();
        (bool ok,) = DEPLOYER.call(data);
        emit log_named_uint("factory deployment", g - gasleft());
        assertTrue(ok);
    }

    function test_gas_create_2donations_4contributors() public {
        (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs) = _large();
        uint256 g = gasleft();
        factory.create(address(usdc), d, ds, c, cs);
        emit log_named_uint("create 2+4", g - gasleft());
    }

    // ------------------------------------------------------------ helpers

    /// A valid random set: 1 or 2 donation recipients with 300–600 bps in
    /// all, 1 to 30 contributors with the rest.
    function _random(uint256 seed)
        internal
        pure
        returns (address[] memory d, uint256[] memory ds, address[] memory c, uint256[] memory cs)
    {
        uint256 nd = 1 + seed % 2;
        uint256 nc = 1 + (seed >> 8) % 30;
        uint256 don = 300 + (seed >> 16) % 301;
        d = new address[](nd);
        ds = new uint256[](nd);
        c = new address[](nc);
        cs = new uint256[](nc);
        uint256 left = don;
        for (uint256 i; i < nd; ++i) {
            d[i] = address(uint160(uint256(keccak256(abi.encode(seed, "d", i)))));
            ds[i] = i + 1 == nd ? left : left / 2;
            left -= ds[i];
        }
        left = 10_000 - don;
        for (uint256 i; i < nc; ++i) {
            c[i] = address(uint160(uint256(keccak256(abi.encode(seed, "c", i)))));
            uint256 r = uint256(keccak256(abi.encode(seed, "s", i)));
            // Leave at least 1 bps for each contributor still to come.
            cs[i] = i + 1 == nc ? left : 1 + r % (left - (nc - i - 1));
            left -= cs[i];
        }
    }
}
