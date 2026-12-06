# Script Hook VI

Plugin scripts (`*.asi`) for GTA VI running under Darner, the Xbox Series compatibility layer for Windows.
It is a drop-in pair of DLLs: Darner is not modified, and nothing is read from the game's data files.

This is an independent project. It is not Alexander Blade's Script Hook V and is not affiliated with it;
it only follows the same plugin model, so anyone who has written a Script Hook V plugin will feel at home.

No game files are included or needed in this repository. Native lists and natives headers made from the
game stay on your machine (see `.gitignore`).

For C# scripts, see [Script Hook VI .NET](https://github.com/Geckomacabre/Script-Hook-VI-DOT-NET).

## Install

Put these next to `darner.exe`:

- `xinput1_4.dll`: the proxy. It forwards XInput to System32 and loads `ScriptHookVI.dll` at start.
- `ScriptHookVI.dll`
- `scripts\*.asi`: plugins. `*.asi` next to the DLL also load.

`ScriptHookVI.log` is written next to the DLL on every launch.

Off switches:

- `SCRIPTHOOKVI=0` in the environment: the proxy does not load it.
- `ScriptHookVI.ini` with `Enabled=0`.
- `DARNER_SHVI=1`: the Darner fork's built-in hook is in use, so this one stands down.

## How it works

1. **Load notification.** `LdrRegisterDllNotification` sees Darner map `darner-image-*.dll`. That happens before any of the image's code runs.
2. **Recognition.** The image is recognised by two unique signatures:
   - the interpreter's native call `lea rcx,[rsp+..]; vzeroupper; call r15`;
   - the script-handler getter.
3. **Native discovery.** Every handler names its own hash with `movabs r, hash; mov [rax], r`.
   - The handler's start comes from the exception directory, following chained unwind entries.
   - A leaf handler starts at `cmp dword [rcx+0x10],0` after int3 padding.
   - A hash found in several functions is a constant and is dropped.
   - On build b99f876b74d4a77f it finds 6854 handlers in about 60 ms, all 6798 known ones among them.
4. **Hook.** The site becomes `jmp thunk`.
   - The thunk saves the volatile state and calls us on an aligned stack.
   - It then runs the call as `vzeroupper; push site+6; jmp r15`, so handlers return straight into the game's code.
5. **Script tick.** Once per game frame (GET_FRAME_COUNT), plugin fibers run on the first script thread whose running script has a handler object.
6. **Plugins.** They load on a thread after the first frame.

## Build

Needs Rust (edition 2024) on Windows x64.

```
cargo build --release
```

Output: `target\release\ScriptHookVI.dll` and `target\release\xinput1_4.dll`.

Tests:

```
SHVI_TEST_IMAGE=<title exe> SHVI_TEST_LIST=<hash rva list> cargo test --release -- --test-threads=1
```

They check the scan against a known list and do a thunk round trip.

## SDK

`sdk\inc\main.h` declares the exports and `invoke<>`.

On this title, entities and vectors take two argument slots each, and the return slots work the same way.

## License

zlib. See [LICENSE](LICENSE).
