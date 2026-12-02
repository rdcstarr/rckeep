/** The command that installs the latest release, copied by the landing page exactly as written. */
export const installCommand = 'curl -fsSL https://get.rckeep.com | bash';

/** Where the app's code, its releases and its disk image live. */
export const repository = {
    source: 'https://github.com/rdcstarr/rckeep',
    latestRelease: 'https://github.com/rdcstarr/rckeep/releases/latest',
} as const;
