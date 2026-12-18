// SPDX-License-Identifier: MIT
pragma solidity 0.8.28;

/// The two ERC-20 functions the split calls.
interface IERC20Minimal {
    function balanceOf(address account) external view returns (uint256);
    function transfer(address to, uint256 amount) external returns (bool);
}

/// @title SulamSplit: the revenue split of one Sulam service (G2).
/// @notice Immutable, no owner, no admin function, no upgrade path.
/// Recipients and their shares are fixed in the constructor. The split
/// handles one ERC-20 token (USDC or USDT), also fixed in the constructor.
///
/// Money flow: the token arrives by plain transfer (the service's Eravon
/// payout). Anyone calls `distribute()`, which credits every recipient its
/// share of what has arrived since the last distribution. Each balance is
/// paid out by `withdraw(recipient)`, which anyone can call and which pays
/// only that recipient. A recipient whose address the token issuer has
/// frozen can't be paid, and that never blocks any other recipient.
///
/// Rounding: each credit is rounded down. The remainder is not credited and
/// stays in the contract; the next distribution includes it.
///
/// Not handled: ETH is refused (no receive or fallback function). ETH forced
/// in (selfdestruct, block reward) and any other token sent here by mistake
/// stay in the contract forever: no one can move them.
contract SulamSplit {
    /// Shares are in basis points: 10000 is the whole.
    uint256 public constant TOTAL_BPS = 10_000;
    /// The donation to the upstream maintainers is at least 3% (G2).
    uint256 public constant MIN_DONATION_BPS = 300;
    /// Bounds the gas of `distribute()`.
    uint256 public constant MAX_RECIPIENTS = 32;

    // `token` and `donationBps` are storage, not `immutable`, on purpose:
    // an immutable is written into the runtime code, so every deployment
    // would have a different code hash. In storage, every split carries the
    // same runtime code and one code hash (recorded in Zikaron). No function
    // writes them after the constructor.

    /// The only token the split handles.
    IERC20Minimal public token;
    /// Sum of the donation shares, in basis points.
    uint256 public donationBps;

    address[] private _donationRecipients;
    uint256[] private _donationShares;
    address[] private _contributors;
    uint256[] private _contributorShares;

    /// Share of each recipient, in basis points (0 for a non-recipient).
    mapping(address => uint256) public shareOf;
    /// True for the upstream maintainers' addresses.
    mapping(address => bool) public isDonationRecipient;

    /// Credited and not yet withdrawn, per recipient.
    mapping(address => uint256) public owed;
    /// Sum of `owed` over all recipients.
    uint256 public totalOwed;
    /// Credited in all, per recipient, since deployment.
    mapping(address => uint256) public totalCredited;
    /// Withdrawn in all, per recipient, since deployment.
    mapping(address => uint256) public totalWithdrawn;

    bool private transient _locked;

    /// One per recipient, at deployment.
    event RecipientSet(address indexed recipient, uint256 shareBps, bool donation);
    /// One per recipient credited by a distribution (amount > 0).
    event Credited(address indexed recipient, uint256 amount);
    /// One per distribution: the amount credited and the remainder carried
    /// to the next distribution.
    event Distributed(uint256 credited, uint256 carried);
    /// One per withdrawal.
    event Withdrawn(address indexed recipient, uint256 amount);

    error ZeroToken();
    error TokenHasNoCode();
    error LengthMismatch();
    error NoDonationRecipient();
    error TooManyRecipients();
    error ZeroRecipient();
    error ForbiddenRecipient(address recipient);
    error DuplicateRecipient(address recipient);
    error ZeroShare(address recipient);
    error DonationTooLow(uint256 donationBps);
    error SharesNotWhole(uint256 totalBps);
    error NothingToDistribute();
    error NothingOwed(address recipient);
    error TransferFailed(address recipient, uint256 amount);
    error Reentrancy();

    modifier nonReentrant() {
        if (_locked) revert Reentrancy();
        _locked = true;
        _;
        _locked = false;
    }

    /// @param token_ The token (USDC or USDT) of the chain the split is deployed on.
    /// @param donationRecipients_ The upstream maintainers' addresses.
    /// @param donationShares_ Their shares, in basis points; at least 300 together.
    /// @param contributors_ The contributors' addresses (operator, node hosts).
    /// @param contributorShares_ Their shares, in basis points.
    /// All shares together are exactly 10000.
    constructor(
        address token_,
        address[] memory donationRecipients_,
        uint256[] memory donationShares_,
        address[] memory contributors_,
        uint256[] memory contributorShares_
    ) {
        if (token_ == address(0)) revert ZeroToken();
        if (token_.code.length == 0) revert TokenHasNoCode();
        if (donationRecipients_.length != donationShares_.length) revert LengthMismatch();
        if (contributors_.length != contributorShares_.length) revert LengthMismatch();
        if (donationRecipients_.length == 0) revert NoDonationRecipient();
        if (donationRecipients_.length + contributors_.length > MAX_RECIPIENTS) revert TooManyRecipients();

        token = IERC20Minimal(token_);

        uint256 donation;
        for (uint256 i; i < donationRecipients_.length; ++i) {
            _add(token_, donationRecipients_[i], donationShares_[i], true);
            donation += donationShares_[i];
        }
        uint256 total = donation;
        for (uint256 i; i < contributors_.length; ++i) {
            _add(token_, contributors_[i], contributorShares_[i], false);
            total += contributorShares_[i];
        }
        if (donation < MIN_DONATION_BPS) revert DonationTooLow(donation);
        if (total != TOTAL_BPS) revert SharesNotWhole(total);

        donationBps = donation;
        _donationRecipients = donationRecipients_;
        _donationShares = donationShares_;
        _contributors = contributors_;
        _contributorShares = contributorShares_;
    }

    function _add(address token_, address recipient, uint256 share, bool donation) private {
        if (recipient == address(0)) revert ZeroRecipient();
        if (recipient == address(this) || recipient == token_) revert ForbiddenRecipient(recipient);
        if (share == 0) revert ZeroShare(recipient);
        // A share above 10000 makes the total exceed 10000; checking it here
        // keeps the sums far from overflow.
        if (share > TOTAL_BPS) revert SharesNotWhole(share);
        if (shareOf[recipient] != 0) revert DuplicateRecipient(recipient);
        shareOf[recipient] = share;
        isDonationRecipient[recipient] = donation;
        emit RecipientSet(recipient, share, donation);
    }

    /// The token balance not yet credited to anyone: new revenue plus the
    /// remainder carried from earlier distributions.
    /// Zero if the balance is below what is owed (it can't be with USDC or USDT).
    function undistributed() public view returns (uint256) {
        uint256 balance = token.balanceOf(address(this));
        return balance > totalOwed ? balance - totalOwed : 0;
    }

    /// Credits every recipient its share of `undistributed()`, rounded down.
    /// Anyone can call it. The remainder stays for the next distribution.
    function distribute() external nonReentrant {
        uint256 amount = undistributed();
        if (amount == 0) revert NothingToDistribute();
        uint256 credited = _creditAll(_donationRecipients, _donationShares, amount)
            + _creditAll(_contributors, _contributorShares, amount);
        totalOwed += credited;
        emit Distributed(credited, amount - credited);
    }

    function _creditAll(address[] storage recipients, uint256[] storage shares, uint256 amount)
        private
        returns (uint256 credited)
    {
        uint256 n = recipients.length;
        for (uint256 i; i < n; ++i) {
            uint256 part = amount * shares[i] / TOTAL_BPS;
            if (part == 0) continue;
            address r = recipients[i];
            owed[r] += part;
            totalCredited[r] += part;
            credited += part;
            emit Credited(r, part);
        }
    }

    /// Pays `recipient` everything owed to it. Anyone can call it; the money
    /// goes only to `recipient`. If the transfer fails (for example, the
    /// token issuer froze `recipient`), the call reverts and the balance
    /// stays owed; no other recipient is affected.
    function withdraw(address recipient) external nonReentrant {
        uint256 amount = owed[recipient];
        if (amount == 0) revert NothingOwed(recipient);
        owed[recipient] = 0;
        totalOwed -= amount;
        totalWithdrawn[recipient] += amount;
        emit Withdrawn(recipient, amount);
        _safeTransfer(recipient, amount);
    }

    /// Accepts tokens that return true, and tokens that return nothing.
    function _safeTransfer(address to, uint256 amount) private {
        (bool ok, bytes memory data) =
            address(token).call(abi.encodeCall(IERC20Minimal.transfer, (to, amount)));
        if (!ok || (data.length != 0 && (data.length != 32 || !abi.decode(data, (bool))))) {
            revert TransferFailed(to, amount);
        }
    }

    /// The upstream maintainers and their shares, in basis points.
    function donationRecipients() external view returns (address[] memory, uint256[] memory) {
        return (_donationRecipients, _donationShares);
    }

    /// The contributors and their shares, in basis points.
    function contributors() external view returns (address[] memory, uint256[] memory) {
        return (_contributors, _contributorShares);
    }
}
