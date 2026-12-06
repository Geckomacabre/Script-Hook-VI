# Script Hook VI

Plugin scripts (`*.asi`) for GTA VI running under larp, in the manner of Script Hook V.

This repository is `ScriptHookVI.dll`, the API that plugins call, plus the SDK header. The hooking
itself is done by larp's Script Hook VI host (`LARP_SHVI=1`). The host hooks the game's native calls,
loads this DLL and the plugins, and runs plugin scripts on the game's own script thread. Every export
here forwards to the host.

The host is not part of upstream larp. You need a larp build that includes it.

This is an independent project. It is not Alexander Blade's Script Hook V and is not affiliated with it.
It only follows the same plugin model, so anyone who has written a Script Hook V plugin will feel at home.

No game files are included in this repository. The native list and any natives header made from the
game stay on your machine (see `.gitignore`).

For C# scripts, see [Script Hook VI .NET](https://github.com/Geckomacabre/Script-Hook-VI-DOT-NET).

## Install

larp's Script Hook VI folder is `LARP_SHVI_DIR` if set, else `shvi` in `LARP_DATA_DIR`, else `shvi`
next to `larp.exe`. In it:

- `ScriptHookVI.dll`
- `natives.txt`: the native list, one `hash rva` pair (hex) per line, made from your own copy of the
  game. The host checks each entry at load: the handler must name its own hash.
- `scripts\*.asi`: the plugins.

Start larp with `LARP_SHVI=1`. The host's lines and the plugins' `shviLog` lines go to larp's log.

## How it works

1. larp's host hooks the game's native call site and loads `natives.txt`.
2. It loads `ScriptHookVI.dll`, hands it its function table (`shvi_set_host`), then loads each
   `scripts\*.asi`.
3. Once a frame, on the game's script thread, it switches into each plugin script whose wait is over.
   A script calls natives, then gives the frame back with `scriptWait`.
4. Tick callbacks (`scriptRegisterTick`) are this DLL's own addition: they all run in one script of
   this DLL's, once a frame.
5. Keyboard handlers get each key change once a frame while the game's window is in front.

## API

`sdk\inc\main.h` declares the exports and `invoke<>`:

- Scripts: `scriptRegister`, `scriptUnregister`, `scriptWait`.
- Ticks: `scriptRegisterTick`, `scriptUnregisterTick`.
- Natives: `nativeInit`, `nativePush64`, `nativeCall`, and `nativeInvoke` (all three in one call).
- Keys: `keyboardHandlerRegister`, `keyboardHandlerUnregister`.
- Misc: `getGameBuild`, `shviLog`, `shviApiVersion` (2).

A native called outside a script or a tick callback is refused and returns zeros. On this title,
entities and vectors take two argument slots each, and the return slots work the same way.

## Build

Needs Rust (edition 2024) on Windows x64.

```
cargo build --release
```

Output: `target\release\ScriptHookVI.dll`, and `ScriptHookVI.dll.lib` to link plugins against.

`cargo test --release` checks the forwarding against a stand-in host.

## License

zlib. See [LICENSE](LICENSE).
