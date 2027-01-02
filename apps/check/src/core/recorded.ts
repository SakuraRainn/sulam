// The releases recorded in Zikaron on Ethereum mainnet that this build of
// sulam-check knows (docs/design/check.md, "What it needs from the release
// record"). Each entry is what `sulam-release check-record` prints, pasted
// at publishing (docs/design/first-mainnet-release.md).

import type { ChainKey } from './chains.ts';

export interface RecordedChain {
  readonly tokens: readonly string[];
  readonly maintainers: readonly { readonly address: string; readonly name: string }[];
  readonly eravonProxyCodeHashes: readonly string[];
}

export interface RecordedRelease {
  readonly version: string;
  readonly manifestSha256: string;
  /** The ledger entry that records the manifest: the hash the registry logs. */
  readonly entryId: string;
  /** The key that anchored it: one of the release root's. */
  readonly anchoredBy: string;
  /** The block of the anchoring transaction on Ethereum mainnet. */
  readonly block: number;
  /** Set by hand when the release is withdrawn. */
  readonly withdrawn: boolean;
  readonly splitCodeHash: string;
  readonly splitInitcodeKeccak: string;
  readonly splitFactory: string;
  readonly minDonationBps: number;
  readonly confirmWindow: number;
  readonly lastRungBuyerBps: number;
  readonly chains: { readonly [K in ChainKey]?: RecordedChain };
}

/** The keys of the "Sulam releases" root (the installer's RELEASE_KEYS), lower case. */
export const RELEASE_KEYS: readonly string[] = ['0x56e432add0c5dd38816c095ce4ef9e07ae5680d7'];

/** Oldest first. */
export const RECORDED: readonly RecordedRelease[] = [
  {
    anchoredBy: '0x56e432add0c5dd38816c095ce4ef9e07ae5680d7',
    block: 26761812,
    chains: {
      base: {
        eravonProxyCodeHashes: [
          '0x231091139f91a9d0914d6e477cb7b93aaac3dc3bbffd0cf452fe6f1fd0cf5519',
          '0x9fcd87aa6d3f7b07234d4eba0cd8277506802498b41c377764ef05b3afb5583f',
        ],
        maintainers: [
          {
            address: '0xDc3Fe44F0f25D13CACb1C4896CD0D321df3146Ee',
            name: 'Xray (XTLS)',
          },
        ],
        tokens: [
          '0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913',
          '0xfde4C96c8593536E31F229EA8f37b2ADa2699bb2',
        ],
      },
      mainnet: {
        eravonProxyCodeHashes: [
          '0x231091139f91a9d0914d6e477cb7b93aaac3dc3bbffd0cf452fe6f1fd0cf5519',
          '0x9fcd87aa6d3f7b07234d4eba0cd8277506802498b41c377764ef05b3afb5583f',
        ],
        maintainers: [
          {
            address: '0xDc3Fe44F0f25D13CACb1C4896CD0D321df3146Ee',
            name: 'Xray (XTLS)',
          },
        ],
        tokens: [
          '0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48',
          '0xdAC17F958D2ee523a2206206994597C13D831ec7',
        ],
      },
      'op-mainnet': {
        eravonProxyCodeHashes: [
          '0x231091139f91a9d0914d6e477cb7b93aaac3dc3bbffd0cf452fe6f1fd0cf5519',
          '0x9fcd87aa6d3f7b07234d4eba0cd8277506802498b41c377764ef05b3afb5583f',
        ],
        maintainers: [
          {
            address: '0xDc3Fe44F0f25D13CACb1C4896CD0D321df3146Ee',
            name: 'Xray (XTLS)',
          },
        ],
        tokens: [
          '0x0b2C639c533813f4Aa9D7837CAf62653d097Ff85',
          '0x94b008aA00579c1307B0EF2c499aD98a8ce58e58',
        ],
      },
      sepolia: {
        eravonProxyCodeHashes: [
          '0x231091139f91a9d0914d6e477cb7b93aaac3dc3bbffd0cf452fe6f1fd0cf5519',
          '0x9fcd87aa6d3f7b07234d4eba0cd8277506802498b41c377764ef05b3afb5583f',
          '0xabf13145f75f09139e0ff2b1ad9f379869ca80fa93451e22ea6dde467938ed47',
        ],
        maintainers: [
          {
            address: '0xDc3Fe44F0f25D13CACb1C4896CD0D321df3146Ee',
            name: 'Xray (XTLS)',
          },
        ],
        tokens: [
          '0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238',
          '0xaA8E23Fb1079EA71e0a56F48a2aA51851D8433D0',
        ],
      },
    },
    confirmWindow: 259200,
    entryId: '0x9d87b7e5595bd73b7df08c793353ea063efcbb61823338a298e60a91c4fe2e49',
    lastRungBuyerBps: 10000,
    manifestSha256: '4e9701ceaa57330396f205301d7234e146b4624b5da343889ac996c7956f6d84',
    minDonationBps: 300,
    splitCodeHash: '0xcd264560e0f828f81b48c1c589f31c5d1c5925ba132b3612b9a15d404caddaab',
    splitFactory: '0x779d8e7A67897cF81494f46B3BCaf34683274088',
    splitInitcodeKeccak: '0xd22a20d493b5079d4b0af5e215d4e16b9b553b71bfff5bea4877f6a096e6e484',
    version: '0.1.0',
    withdrawn: false,
  },
];
