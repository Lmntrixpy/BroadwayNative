# BroadwayNative iOS / iPadOS app

**Status: not started (milestone M9).**

The SwiftUI + Metal + AVAudioEngine application will live here. It will link
a Rust static library exposing a C ABI (`bn_emu_*`) plus the AOT archives
produced by `bn build`, and contain no emulation logic of its own. The Xcode
project is intentionally not created yet so no non-functional UI is shipped.
