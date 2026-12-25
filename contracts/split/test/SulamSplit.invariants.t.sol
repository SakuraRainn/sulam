// SPDX-License-Identifier: MIT
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {CommonBase} from "forge-std/Base.sol";
import {StdCheats} from "forge-std/StdCheats.sol";
import {StdUtils} from "forge-std/StdUtils.sol";
import {SulamSplit} from "../src/SulamSplit.sol";
import {SulamSplitFactory} from "../src/SulamSplitFactory.sol";
import {MockUSDC, NoReturnToken, ITransferHook} from "./mocks/MockUSDC.sol";

/// Invariant tests of SulamSplit. A handler deploys splits with random
/// valid recipient sets (2 to 32 recipients, random shares summing to 10000,
/// donation at least 300 bps) on a USDC-like token (returns true, freeze
/// list, transfer hook) or a USDT-like token (returns nothing, block list),
/// and drives random sequences of payments, distributions, withdrawals,
/// freezes, reentrancy attempts, ETH sends and foreign-token sends. Every
/// second split is created through SulamSplitFactory, the others directly,
/// so both kinds go through every check below.
///
/// Checks that need the state just before and after one call (exact credits
/// of a distribution, who a withdrawal pays, a frozen recipient blocking no
/// one, reentrancy) are made in the handler and recorded as violations; the
/// invariants below fail if any was recorded.

/// Tries to call the split back while it transfers tokens out.
contract InvariantReenterer is ITransferHook {
    address public target;
    bool public fired;
    bool public allBlocked;
    address private _owner;

    constructor() {
        _owner = msg.sender;
    }

    function arm(address target_) external {
        require(msg.sender == _owner, "owner");
        target = target_;
        fired = false;
        allBlocked = true;
    }

    function disarm() external {
        require(msg.sender == _owner, "owner");
        target = address(0);
    }

    function onTransfer(address from, address, uint256) external {
        if (target == address(0) || from != target || fired) return;
        fired = true;
        SulamSplit split = SulamSplit(target);
        try split.distribute() {
            allBlocked = false;
        } catch (bytes memory err) {
            if (bytes4(err) != SulamSplit.Reentrancy.selector) allBlocked = false;
        }
        (address[] memory c,) = split.contributors();
        (address[] memory d,) = split.donationRecipients();
        address other = c.length > 0 ? c[0] : d[0];
        try split.withdraw(other) {
            allBlocked = false;
        } catch (bytes memory err) {
            if (bytes4(err) != SulamSplit.Reentrancy.selector) allBlocked = false;
        }
    }
}

contract SplitHandler is CommonBase, StdCheats, StdUtils {
    uint256 internal constant T = 10_000;
    uint256 public constant MAX_SPLITS = 4;
    /// Largest single payment: 1,000,000 tokens with 6 decimals.
    uint256 public constant MAX_PAYMENT = 1e12;

    struct S {
        SulamSplit split;
        bool usdt; // false: MockUSDC; true: NoReturnToken
        address[] recipients; // donation recipients first, then contributors
        uint256[] shares;
        bool[] donation;
        uint256 donationBps;
        uint256 received; // the split's token, by transfer or mint
        uint256 foreignReceived; // the foreign token
        uint256 distributions;
        uint256 sumA; // sum of undistributed() at each distribution
        uint256 receivedAtLast; // `received` at the last distribution
        uint256 creditedAtLast; // sum of totalCredited right after it
    }

    MockUSDC public usdc;
    NoReturnToken public usdt;
    MockUSDC public foreign;
    InvariantReenterer public reenterer;
    SulamSplitFactory public factory;

    S[] internal _splits;

    // Violations found in the handler, checked by the invariants.
    uint256 public badDistributeCredit; // (4) a credit is not floor(A*s/T)
    uint256 public badDistributeCarry; // (4) carry >= number of recipients
    uint256 public distributeBlocked; // (5) distribute reverted with money to distribute
    uint256 public withdrawBlocked; // (5) a non-frozen recipient could not withdraw
    uint256 public frozenWithdrawChanged; // (5) a failed withdrawal changed state
    uint256 public withdrawPaidWrong; // (6) a withdrawal paid someone else or a wrong amount
    uint256 public withdrawNothingPaid; // (6) withdraw with nothing owed did not revert
    uint256 public reentryNotBlocked; // a reentrant call was not refused
    uint256 public ethAccepted; // the split took ETH
    uint256 public foreignChangedAccounting; // a foreign token changed the split's books
    uint256 public factoryAddressWrong; // a factory split is not at factory.predict(...)

    // Coverage counters, to show the run did something.
    uint256 public nDistribute;
    uint256 public nWithdraw;
    uint256 public nWithdrawFrozen;
    uint256 public nReentry;
    uint256 public nViaFactory;

    constructor() {
        usdc = new MockUSDC();
        usdt = new NoReturnToken();
        foreign = new MockUSDC();
        reenterer = new InvariantReenterer();
        factory = new SulamSplitFactory();
        usdc.setHook(address(reenterer));
        _deployMax();
    }

    // ------------------------------------------------------------ views

    function splitCount() external view returns (uint256) {
        return _splits.length;
    }

    function splitAt(uint256 i) external view returns (SulamSplit) {
        return _splits[i].split;
    }

    function recipientsOf(uint256 i)
        external
        view
        returns (address[] memory recipients, uint256[] memory shares, bool[] memory donation)
    {
        S storage s = _splits[i];
        return (s.recipients, s.shares, s.donation);
    }

    function books(uint256 i)
        external
        view
        returns (
            uint256 received,
            uint256 foreignReceived,
            uint256 distributions,
            uint256 sumA,
            uint256 receivedAtLast,
            uint256 creditedAtLast,
            uint256 donationBps
        )
    {
        S storage s = _splits[i];
        return
            (s.received, s.foreignReceived, s.distributions, s.sumA, s.receivedAtLast, s.creditedAtLast, s.donationBps);
    }

    function tokenBalance(uint256 i) public view returns (uint256) {
        S storage s = _splits[i];
        return s.usdt ? usdt.balanceOf(address(s.split)) : usdc.balanceOf(address(s.split));
    }

    function isFrozen(uint256 i, address a) public view returns (bool) {
        S storage s = _splits[i];
        return s.usdt ? usdt.blocked(a) : usdc.frozen(a);
    }

    // ------------------------------------------------------------ actions

    /// Deploys a split with a random valid recipient set, up to MAX_SPLITS.
    function deploySplit(uint256 seed) external {
        if (_splits.length >= MAX_SPLITS) return;
        uint256 n = bound(seed, 2, 32);
        uint256 nd = bound(uint256(keccak256(abi.encode(seed, "nd"))), 1, n);
        // Contributors need at least 1 bps each.
        uint256 maxDon = nd == n ? T : T - (n - nd);
        uint256 minDon = nd > 300 ? nd : 300;
        uint256 don = nd == n ? T : bound(uint256(keccak256(abi.encode(seed, "don"))), minDon, maxDon);
        _deploy(seed, n, nd, don, uint256(keccak256(abi.encode(seed, "kind"))) % 2 == 1);
    }

    /// Pays the split by plain token transfer: dust, small, medium or large.
    function pay(uint256 si, uint256 amount, uint256 mode) external {
        S storage s = _pick(si);
        mode = mode % 4;
        if (mode == 0) amount = bound(amount, 1, 99);
        else if (mode == 1) amount = bound(amount, 1, 1e6);
        else if (mode == 2) amount = bound(amount, 1, 1e9);
        else amount = bound(amount, 1, MAX_PAYMENT);
        // The payer is never frozen.
        if (s.usdt) {
            usdt.mint(address(this), amount);
            usdt.transfer(address(s.split), amount);
        } else {
            usdc.mint(address(this), amount);
            require(usdc.transfer(address(s.split), amount), "pay");
        }
        s.received += amount;
    }

    /// Anyone calls distribute(): it must succeed whenever there is money to
    /// distribute (frozen recipients or not), credit each recipient exactly
    /// floor(A * share / 10000), and carry less than one unit per recipient.
    function distribute(uint256 si, address caller) external {
        S storage s = _pick(si);
        SulamSplit split = s.split;
        uint256 a = split.undistributed();
        uint256 n = s.recipients.length;
        uint256[] memory before = new uint256[](n);
        for (uint256 i; i < n; ++i) {
            before[i] = split.totalCredited(s.recipients[i]);
        }
        vm.prank(caller);
        try split.distribute() {
            if (a == 0) {
                distributeBlocked++; // should have reverted; counted as a wrong outcome
                return;
            }
            nDistribute++;
            uint256 credited;
            for (uint256 i; i < n; ++i) {
                uint256 got = split.totalCredited(s.recipients[i]) - before[i];
                if (got != a * s.shares[i] / T) badDistributeCredit++;
                credited += got;
            }
            if (a - credited >= n) badDistributeCarry++;
            s.distributions++;
            s.sumA += a;
            s.receivedAtLast = s.received;
            s.creditedAtLast = _sumCredited(s);
        } catch (bytes memory err) {
            if (a != 0 || bytes4(err) != SulamSplit.NothingToDistribute.selector) distributeBlocked++;
        }
    }

    /// Anyone calls withdraw(r) for a random recipient (or a stranger).
    function withdraw(uint256 si, uint256 ri, address caller) external {
        _withdraw(si, ri, caller, false);
    }

    /// As withdraw, with the token's transfer hook calling the split back.
    function withdrawReentrant(uint256 si, uint256 ri, address caller) external {
        _withdraw(si, ri, caller, true);
    }

    /// The token issuer freezes or unfreezes a recipient.
    function setFrozen(uint256 si, uint256 ri, bool value) external {
        S storage s = _pick(si);
        address r = s.recipients[ri % s.recipients.length];
        if (s.usdt) usdt.setBlocked(r, value);
        else usdc.setFrozen(r, value);
    }

    /// ETH sent to the split, plainly, with data, or with a call: all revert.
    function sendEth(uint256 si, uint256 amount, uint256 mode) external {
        S storage s = _pick(si);
        amount = bound(amount, 1, 100 ether);
        vm.deal(address(this), amount);
        bytes memory data;
        mode = mode % 4;
        if (mode == 1) data = hex"deadbeef";
        else if (mode == 2) data = abi.encodeCall(SulamSplit.distribute, ());
        else if (mode == 3) data = abi.encodeCall(SulamSplit.withdraw, (s.recipients[0]));
        (bool ok,) = address(s.split).call{value: amount}(data);
        if (ok || address(s.split).balance != 0) ethAccepted++;
    }

    /// Another token sent to the split by mistake: it changes nothing in the
    /// split's books and stays there.
    function sendForeign(uint256 si, uint256 amount) external {
        S storage s = _pick(si);
        amount = bound(amount, 1, MAX_PAYMENT);
        SulamSplit split = s.split;
        uint256 und = split.undistributed();
        uint256 owedTotal = split.totalOwed();
        foreign.mint(address(this), amount);
        require(foreign.transfer(address(split), amount), "foreign");
        s.foreignReceived += amount;
        if (split.undistributed() != und || split.totalOwed() != owedTotal) foreignChangedAccounting++;
    }

    // ------------------------------------------------------------ internals

    function _pick(uint256 si) internal view returns (S storage) {
        return _splits[si % _splits.length];
    }

    function _sumCredited(S storage s) internal view returns (uint256 sum) {
        for (uint256 i; i < s.recipients.length; ++i) {
            sum += s.split.totalCredited(s.recipients[i]);
        }
    }

    function _withdraw(uint256 si, uint256 ri, address caller, bool reenter) internal {
        si = si % _splits.length;
        S storage s = _splits[si];
        SulamSplit split = s.split;
        uint256 n = s.recipients.length;
        // One time in 8, a stranger who is owed nothing.
        address r =
            ri % 8 == 7 ? address(uint160(uint256(keccak256(abi.encode(ri, "stranger"))))) : s.recipients[ri % n];
        uint256 amount = split.owed(r);
        bool frozen = isFrozen(si, r);
        if (reenter && !s.usdt) reenterer.arm(address(split));

        uint256[] memory before = new uint256[](n);
        for (uint256 i; i < n; ++i) {
            before[i] = _bal(s, s.recipients[i]);
        }
        uint256 callerBefore = _bal(s, caller);
        uint256 rBefore = _bal(s, r);
        uint256 splitBefore = tokenBalance(si);
        uint256 owedBefore = split.totalOwed();

        vm.prank(caller);
        try split.withdraw(r) {
            if (amount == 0) withdrawNothingPaid++;
            if (frozen) withdrawPaidWrong++; // a frozen address can't receive
            nWithdraw++;
            // r got exactly what it was owed, the split lost exactly that,
            // and no one else's balance moved.
            if (_bal(s, r) != rBefore + amount) withdrawPaidWrong++;
            if (tokenBalance(si) != splitBefore - amount) withdrawPaidWrong++;
            if (split.owed(r) != 0 || split.totalOwed() != owedBefore - amount) withdrawPaidWrong++;
            for (uint256 i; i < n; ++i) {
                address x = s.recipients[i];
                if (x != r && _bal(s, x) != before[i]) withdrawPaidWrong++;
            }
            if (caller != r && caller != address(split) && _bal(s, caller) != callerBefore) withdrawPaidWrong++;
        } catch (bytes memory err) {
            if (amount == 0) {
                if (bytes4(err) != SulamSplit.NothingOwed.selector) withdrawNothingPaid++;
            } else if (frozen) {
                nWithdrawFrozen++;
                if (bytes4(err) != SulamSplit.TransferFailed.selector) withdrawBlocked++;
                if (split.owed(r) != amount || split.totalOwed() != owedBefore) frozenWithdrawChanged++;
            } else {
                withdrawBlocked++;
            }
        }

        if (reenter && !s.usdt) {
            if (reenterer.fired()) {
                nReentry++;
                if (!reenterer.allBlocked()) reentryNotBlocked++;
            }
            reenterer.disarm();
        }
    }

    function _bal(S storage s, address a) internal view returns (uint256) {
        return s.usdt ? usdt.balanceOf(a) : usdc.balanceOf(a);
    }

    /// The first split: 32 recipients, the largest set, with 1 bps shares.
    function _deployMax() internal {
        _deploy(0, 32, 4, 300, false);
    }

    function _deploy(uint256 seed, uint256 n, uint256 nd, uint256 don, bool onUsdt) internal {
        address[] memory d = new address[](nd);
        uint256[] memory ds = _partition(don, nd, uint256(keccak256(abi.encode(seed, "ds"))));
        address[] memory c = new address[](n - nd);
        uint256[] memory cs = _partition(T - don, n - nd, uint256(keccak256(abi.encode(seed, "cs"))));
        uint256 id = _splits.length;
        for (uint256 i; i < nd; ++i) {
            d[i] = _addr(id, i);
        }
        for (uint256 i; i < n - nd; ++i) {
            c[i] = _addr(id, nd + i);
        }
        address tok = onUsdt ? address(usdt) : address(usdc);
        SulamSplit split;
        if (id % 2 == 0) {
            split = new SulamSplit(tok, d, ds, c, cs);
        } else {
            address predicted = factory.predict(tok, d, ds, c, cs);
            split = SulamSplit(factory.create(tok, d, ds, c, cs));
            if (address(split) != predicted) ++factoryAddressWrong;
            ++nViaFactory;
        }

        S storage s = _splits.push();
        s.split = split;
        s.usdt = onUsdt;
        s.donationBps = don;
        for (uint256 i; i < nd; ++i) {
            s.recipients.push(d[i]);
            s.shares.push(ds[i]);
            s.donation.push(true);
        }
        for (uint256 i; i < n - nd; ++i) {
            s.recipients.push(c[i]);
            s.shares.push(cs[i]);
            s.donation.push(false);
        }
    }

    /// `total` in `k` parts of at least 1 each. Many parts are small, so
    /// rounding is exercised; one is often large.
    function _partition(uint256 total, uint256 k, uint256 seed) internal pure returns (uint256[] memory parts) {
        parts = new uint256[](k);
        if (k == 0) return parts;
        uint256 left = total - k; // the part above 1 still to hand out
        for (uint256 i; i < k; ++i) {
            uint256 extra;
            if (i == k - 1) {
                extra = left;
            } else {
                uint256 r = uint256(keccak256(abi.encode(seed, i)));
                // Half the time a small part, else a random share of what is left.
                extra = r % 2 == 0 ? (r >> 8) % 4 : (r >> 8) % (left + 1);
                if (extra > left) extra = left;
            }
            parts[i] = 1 + extra;
            left -= extra;
        }
    }

    function _addr(uint256 id, uint256 i) internal pure returns (address) {
        return address(uint160(uint256(keccak256(abi.encode("sulam-split-recipient", id, i)))));
    }
}

/// forge-config: default.invariant.runs = 128
/// forge-config: default.invariant.depth = 64
/// forge-config: default.invariant.fail-on-revert = true
contract SulamSplitInvariants is Test {
    /// The code hash of contracts/split/README.md, "Code hash".
    bytes32 internal constant CODE_HASH = 0xcd264560e0f828f81b48c1c589f31c5d1c5925ba132b3612b9a15d404caddaab;
    uint256 internal constant T = 10_000;

    SplitHandler internal handler;

    function setUp() public {
        handler = new SplitHandler();
        targetContract(address(handler));
    }

    /// (1) No money is created or lost: what was withdrawn plus what the
    /// split holds is everything it ever received (its own token only).
    function invariant_moneyConserved() public view {
        for (uint256 i; i < handler.splitCount(); ++i) {
            SulamSplit split = handler.splitAt(i);
            (address[] memory rs,,) = handler.recipientsOf(i);
            (uint256 received,,,,,,) = handler.books(i);
            uint256 withdrawn;
            for (uint256 j; j < rs.length; ++j) {
                withdrawn += split.totalWithdrawn(rs[j]);
            }
            assertEq(withdrawn + handler.tokenBalance(i), received, "withdrawn + balance != received");
        }
    }

    /// (2) Credited minus withdrawn is what is owed, and totalOwed is the sum
    /// of owed[r].
    function invariant_owedIsCreditedMinusWithdrawn() public view {
        for (uint256 i; i < handler.splitCount(); ++i) {
            SulamSplit split = handler.splitAt(i);
            (address[] memory rs,,) = handler.recipientsOf(i);
            uint256 credited;
            uint256 withdrawn;
            uint256 owedSum;
            for (uint256 j; j < rs.length; ++j) {
                credited += split.totalCredited(rs[j]);
                withdrawn += split.totalWithdrawn(rs[j]);
                owedSum += split.owed(rs[j]);
                assertEq(split.totalCredited(rs[j]) - split.totalWithdrawn(rs[j]), split.owed(rs[j]), "per recipient");
            }
            assertEq(credited - withdrawn, split.totalOwed(), "credited - withdrawn != totalOwed");
            assertEq(owedSum, split.totalOwed(), "sum owed != totalOwed");
        }
    }

    /// (3) Nothing is credited beyond what was received, and undistributed()
    /// is the balance minus what is owed (the balance never falls below it).
    function invariant_creditedWithinReceived() public view {
        for (uint256 i; i < handler.splitCount(); ++i) {
            SulamSplit split = handler.splitAt(i);
            (address[] memory rs,,) = handler.recipientsOf(i);
            (uint256 received,,,,,,) = handler.books(i);
            uint256 credited;
            for (uint256 j; j < rs.length; ++j) {
                credited += split.totalCredited(rs[j]);
            }
            assertLe(credited, received, "credited > received");
            uint256 balance = handler.tokenBalance(i);
            assertGe(balance, split.totalOwed(), "balance < totalOwed");
            assertEq(split.undistributed(), balance - split.totalOwed(), "undistributed");
            assertEq(credited + split.undistributed(), received, "credited + carry != received");
        }
    }

    /// (4) Rounding: every credit was floor(A * share / 10000) (checked in the
    /// handler); each recipient's total is within one unit per distribution
    /// of its share of what was received; the remainder after the last
    /// distribution is below the number of recipients and still in the
    /// balance; one more distribution now leaves less than that, too.
    function invariant_roundingBoundedAndCarried() public {
        assertEq(handler.badDistributeCredit(), 0, "credit != floor(A*s/T)");
        assertEq(handler.badDistributeCarry(), 0, "carry >= recipients");
        for (uint256 i; i < handler.splitCount(); ++i) {
            SulamSplit split = handler.splitAt(i);
            (address[] memory rs, uint256[] memory sh,) = handler.recipientsOf(i);
            (uint256 received,, uint256 dists, uint256 sumA, uint256 recvLast, uint256 credLast,) = handler.books(i);
            for (uint256 j; j < rs.length; ++j) {
                uint256 c = split.totalCredited(rs[j]);
                // Sum of floors: at most the exact sum, less than one below it per distribution.
                assertLe(c * T, sumA * sh[j], "credited above floor sum");
                if (dists == 0) assertEq(c, 0, "credited before any distribution");
                else assertGt(c * T + dists * T, sumA * sh[j], "credited below floor sum");
                // Against its share of what had been received at the last distribution.
                assertGe(c * T + dists * T, recvLast * sh[j], "short of share by more than 1 per distribution");
            }
            if (dists > 0) {
                assertLt(recvLast - credLast, rs.length, "carry after last distribution");
                assertEq(split.undistributed(), (received - recvLast) + (recvLast - credLast), "carry not in balance");
            }
        }
        _finalDistribution();
    }

    /// (5) A frozen recipient never blocks distribute() or another
    /// recipient's withdraw; a failed withdrawal leaves the balance owed.
    function invariant_frozenBlocksNoOne() public view {
        assertEq(handler.distributeBlocked(), 0, "distribute blocked");
        assertEq(handler.withdrawBlocked(), 0, "withdraw blocked");
        assertEq(handler.frozenWithdrawChanged(), 0, "frozen withdraw changed state");
    }

    /// (6) withdraw(r) pays only r, exactly owed[r]; with nothing owed it
    /// reverts. Reentrant calls during the transfer are refused.
    function invariant_withdrawPaysOnlyRecipient() public view {
        assertEq(handler.withdrawPaidWrong(), 0, "withdraw paid wrong");
        assertEq(handler.withdrawNothingPaid(), 0, "withdraw with nothing owed");
        assertEq(handler.reentryNotBlocked(), 0, "reentry not blocked");
    }

    /// (7) Recipients, shares, token and donation never change after
    /// construction, and every split has the one recorded code hash.
    function invariant_setFixedAndOneCodeHash() public view {
        for (uint256 i; i < handler.splitCount(); ++i) {
            SulamSplit split = handler.splitAt(i);
            assertEq(address(split).codehash, CODE_HASH, "code hash");
            (address[] memory rs, uint256[] memory sh, bool[] memory don) = handler.recipientsOf(i);
            (address[] memory d, uint256[] memory ds) = split.donationRecipients();
            (address[] memory c, uint256[] memory cs) = split.contributors();
            assertEq(d.length + c.length, rs.length, "recipient count");
            for (uint256 j; j < rs.length; ++j) {
                bool isD = j < d.length;
                assertEq(isD ? d[j] : c[j - d.length], rs[j], "recipient");
                assertEq(isD ? ds[j] : cs[j - d.length], sh[j], "share");
                assertEq(isD, don[j], "kind");
                assertEq(split.shareOf(rs[j]), sh[j], "shareOf");
                assertEq(split.isDonationRecipient(rs[j]), don[j], "isDonationRecipient");
            }
            address tok = address(split.token());
            assertTrue(tok == address(handler.usdc()) || tok == address(handler.usdt()), "token");
        }
    }

    /// (8) The donation shares sum to donationBps, at least 300; all shares
    /// sum to 10000.
    function invariant_donationAtLeastThreePercent() public view {
        for (uint256 i; i < handler.splitCount(); ++i) {
            SulamSplit split = handler.splitAt(i);
            (address[] memory rs, uint256[] memory sh, bool[] memory don) = handler.recipientsOf(i);
            (,,,,,, uint256 donationBps) = handler.books(i);
            uint256 donSum;
            uint256 all;
            for (uint256 j; j < rs.length; ++j) {
                if (split.isDonationRecipient(rs[j])) donSum += split.shareOf(rs[j]);
                all += split.shareOf(rs[j]);
                assertEq(split.isDonationRecipient(rs[j]), don[j], "kind");
                assertEq(split.shareOf(rs[j]), sh[j], "share");
            }
            assertEq(donSum, split.donationBps(), "donation sum");
            assertEq(donSum, donationBps, "donation as deployed");
            assertGe(donSum, 300, "donation < 300");
            assertEq(all, T, "shares != 10000");
        }
    }

    /// ETH is always refused; a foreign token never changes the books and
    /// stays in the split.
    function invariant_ethRefusedForeignIgnored() public view {
        assertEq(handler.ethAccepted(), 0, "eth accepted");
        assertEq(address(handler.factory()).balance, 0, "factory eth balance");
        assertEq(handler.foreignChangedAccounting(), 0, "foreign token changed accounting");
        for (uint256 i; i < handler.splitCount(); ++i) {
            SulamSplit split = handler.splitAt(i);
            assertEq(address(split).balance, 0, "eth balance");
            (, uint256 foreignReceived,,,,,) = handler.books(i);
            assertEq(handler.foreign().balanceOf(address(split)), foreignReceived, "foreign balance");
        }
    }

    /// Every split created through the factory is at the address its
    /// `predict` gave for the same arguments.
    function invariant_factorySplitAtPredictedAddress() public view {
        assertEq(handler.factoryAddressWrong(), 0, "factory split not at predict()");
        assertEq(handler.nViaFactory(), handler.splitCount() / 2, "every second split via the factory");
    }

    /// One more distribution, then the state is put back: the remainder is
    /// below the number of recipients and all of it is still undistributed.
    function _finalDistribution() internal {
        for (uint256 i; i < handler.splitCount(); ++i) {
            SulamSplit split = handler.splitAt(i);
            uint256 a = split.undistributed();
            if (a == 0) continue;
            (address[] memory rs,,) = handler.recipientsOf(i);
            uint256 snap = vm.snapshotState();
            split.distribute();
            uint256 carry = split.undistributed();
            assertLt(carry, rs.length, "final carry >= recipients");
            assertEq(handler.tokenBalance(i) - split.totalOwed(), carry, "final carry not in balance");
            vm.revertToState(snap);
        }
    }
}
