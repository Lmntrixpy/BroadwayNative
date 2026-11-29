# Wii IOS Emulation

"IOS" here is the Wii's operating system running on Starlet, **not** Apple iOS.

**Status: not implemented (milestone M7).**

## Planned approach

Two strategies are possible and both are kept open by the architecture:

1. **LLE**: run the user's own IOS binaries on the Starlet ARM interpreter
   (`bn-starlet`). Most accurate, most expensive.
2. **HLE**: implement IOS resource managers in Rust (`bn-ios-services`):
   `/dev/es`, `/dev/fs`, `/dev/di`, `/dev/usb/*`, `/dev/net/*`, `/dev/stm`,
   `/dev/sdio`, behind the IPC mechanism in `bn-ios-emulation`.

The first target is the minimal set needed to boot System Menu 4.3 (IOS80):
ES (title/ticket management, launch), FS (NAND files), STM, and parts of DI.

Every unimplemented ioctl must return an explicit error and be logged with
device, command and arguments. A table of supported and missing calls will be
kept here once work starts.
