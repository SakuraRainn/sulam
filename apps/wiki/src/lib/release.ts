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

const version = '0.0.2';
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
  /** The first release meant for mainnet (not published yet). */
  mainnetFrom: '0.1.0',
  installers: {
    x86_64: {
      name: `sulam-${version}-linux-x86_64`,
      sha256: '920fca908021e48910875894fa8e0622c9ec723a0d07d8f9b7888c1235c860a3',
    },
    aarch64: {
      name: `sulam-${version}-linux-aarch64`,
      sha256: '129ea035a3886fa72b1bbba9237e38cfbe73203f77a2fdec06624f07134637fd',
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
