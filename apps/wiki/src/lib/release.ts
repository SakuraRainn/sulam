// The Sulam release the install guide installs: the one place its version,
// file names and hashes are written (docs/design/release.md, "Release
// workflow", step 7). Pages take every version, name, hash and download URL
// from here; test/release.test.ts checks that none is written by hand.

export type Arch = 'x86_64' | 'aarch64';

export interface Installer {
  readonly name: string;
  /** SHA-256 of the file, as the release's SHA256SUMS lists it. */
  readonly sha256: string;
}

const version = '0.0.3';
const tag = `v${version}`;
const repo = 'https://github.com/SakuraRainn/sulam';
const download = `${repo}/releases/download/${tag}`;

export const RELEASE = {
  version,
  tag,
  repo,
  /** The folder of the release's files: `<download>/<name>`. */
  download,
  /** The network this release is for. */
  network: 'sepolia' as const,
  status: {
    en: 'Sepolia rehearsal, not for mainnet',
    zh: 'Sepolia 演练版，不用于主网',
  },
  /** The release after this one, named in the main page's notice. */
  next: '0.0.4',
  /** The first release meant for mainnet (not published yet). */
  mainnetFrom: '0.1.0',
  installers: {
    x86_64: {
      name: `sulam-${version}-linux-x86_64`,
      sha256: '57d91773050b9f3759a5eb4ba15be8efa5128a06fa65a17d77393556665c3a2c',
    },
    aarch64: {
      name: `sulam-${version}-linux-aarch64`,
      sha256: '8ad9ffd6df5ac0dc85fe872f0b34336ae20aab8e780845e7c8927e3eb0860a08',
    },
  } satisfies Record<Arch, Installer>,
  /** The installer's name with the architecture left to `$(uname -m)`. */
  installerPattern: `sulam-${version}-linux-`,
  sums: 'SHA256SUMS',
  /** The release ledger kit of the Sepolia test root (`--record`). */
  record: 'sulam-releases.zkit',
};

/** The download URL of one file of the release. */
export function releaseUrl(name: string): string {
  return `${RELEASE.download}/${name}`;
}
