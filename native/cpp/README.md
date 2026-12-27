# The phone's audio engines

`stage/` (the 3d room) and `fx/` (the mixer) are copied unchanged from
[Mochy Music](https://github.com/realidkroo/mochy-music) by realidkroo, GPL-3.0,
at commit 7d1e6b3 (app 10.2.2). The reverb and 8d in `../src/audio/lab.rs` and the
room presets in `../src/audio/room.rs` are Rust ports of its Kotlin.

`third_party/jamesdsp_eel2/` is what mixer scripts run on, also copied unchanged.

Only these files are new here:

- `shim.cpp` takes the place of the Android jni files.
- `pc_stubs.cpp` leaves out third-party effect libraries, which are built for Android.
- `win/dirent.h` stands in for a header Windows lacks. The sandbox leaves out the code that uses it.

Credits inside that code:

- `fx/reverb/progenitor.*`: from sndfilter by Sean Connelly, MIT (see the file header).
- `third_party/jamesdsp_eel2/`: libjamesdsp by James Fung, GPL-2 (see `LICENSE-libjamesdsp-GPL2`), around EEL2 by Cockos.
- `../assets/stage_hrtf.bin`: MIT KEMAR ear measurements, Bill Gardner and Keith Martin.
