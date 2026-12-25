// SPDX-License-Identifier: MIT
pragma solidity 0.8.28;

import {SulamSplit} from "./SulamSplit.sol";

/// @title SulamSplitFactory: creates SulamSplit contracts by CREATE2.
/// @notice One per chain, at the same address on every chain. No owner, no
/// admin function, no upgrade path, no storage. It holds no money: no
/// function is payable and there is no receive or fallback function.
///
/// `create` deploys SulamSplit's creation code followed by the ABI-encoded
/// constructor arguments, with the salt `keccak256` of those arguments. The
/// same arguments always give the same address, so a split can be proved
/// from the chain alone: read its token and shares with its getters,
/// encode them again, and recompute the CREATE2 address from this factory
/// (docs/design/split-factory.md, "Proving a split made by the factory").
/// SulamSplit's constructor does not read its caller, so a split created
/// here is the same as one deployed directly.
contract SulamSplitFactory {
    /// @notice A split was created.
    /// @param split The new split's address.
    /// @param token The token it handles.
    /// @param salt The CREATE2 salt: `keccak256` of the constructor arguments.
    event SplitCreated(address indexed split, address indexed token, bytes32 salt);

    /// @notice A split with these arguments already exists.
    /// @param split Its address.
    error SplitExists(address split);

    /// @notice Creates the split with these arguments. Anyone may call it.
    /// SulamSplit's constructor checks the arguments; its errors pass
    /// through unchanged.
    /// @param token The token (USDC or USDT) of this chain.
    /// @param donationRecipients The upstream maintainers' addresses.
    /// @param donationShares Their shares, in basis points; at least 300 together.
    /// @param contributors The contributors' addresses.
    /// @param contributorShares Their shares, in basis points.
    /// @return split The new split's address, the one `predict` returns.
    function create(
        address token,
        address[] calldata donationRecipients,
        uint256[] calldata donationShares,
        address[] calldata contributors,
        uint256[] calldata contributorShares
    ) external returns (address split) {
        bytes memory args = abi.encode(token, donationRecipients, donationShares, contributors, contributorShares);
        bytes32 salt = keccak256(args);
        address predicted = _address(salt, args);
        if (predicted.code.length != 0) revert SplitExists(predicted);
        split = address(
            new SulamSplit{salt: salt}(token, donationRecipients, donationShares, contributors, contributorShares)
        );
        // The only call is the creation of a SulamSplit, whose constructor
        // calls no other contract.
        // forge-lint: disable-next-line(reentrancy-events)
        emit SplitCreated(split, token, salt);
    }

    /// @notice The address `create` gives for these arguments, whether or
    /// not the split exists yet. It does not check the arguments.
    /// @param token The token.
    /// @param donationRecipients The upstream maintainers' addresses.
    /// @param donationShares Their shares, in basis points.
    /// @param contributors The contributors' addresses.
    /// @param contributorShares Their shares, in basis points.
    /// @return split The split's address.
    function predict(
        address token,
        address[] calldata donationRecipients,
        uint256[] calldata donationShares,
        address[] calldata contributors,
        uint256[] calldata contributorShares
    ) external view returns (address split) {
        bytes memory args = abi.encode(token, donationRecipients, donationShares, contributors, contributorShares);
        return _address(keccak256(args), args);
    }

    /// The CREATE2 address of SulamSplit's creation code followed by `args`,
    /// deployed by this factory with `salt`.
    function _address(bytes32 salt, bytes memory args) private view returns (address) {
        // One dynamic part follows a fixed one: the bytes can't be read two ways.
        // forge-lint: disable-next-line(encode-packed-collision)
        bytes32 initHash = keccak256(abi.encodePacked(type(SulamSplit).creationCode, args));
        return address(uint160(uint256(keccak256(abi.encodePacked(bytes1(0xff), address(this), salt, initHash)))));
    }
}
