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
- `native-names.txt` (optional): native names for plugins built with ScriptHook VI's SDK (see
  below). Make it with `tools\make-native-names.py` from that project's NativeDB table.
- `scripts\*.asi`: the plugins. Put ones you want to keep but not load in `scripts-off\`.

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

## larp's additions (`sdk\inc\larp.h`)

A plugin that exports `larp_set_host(const LarpApi*) -> int` is handed larp's own table right after it
loads (version 5 now; fields are only added at the end):

- Version 1, a mod menu drawn by larp's overlay: `menu_show` / `menu_hide` (a panel at the left or right),
  `hud_show` / `hud_hide` (a small panel bottom right), `hold_input` (the game gets no input while the
  menu is open) and `pad_buttons` (the pads, read even while input is held).
- Version 2, `script_call` / `script_unpin`: the game's own script wrappers that create a ped, an object
  or a vehicle, switch the player to another person, and finalize or apply an appearance request. The
  async natives behind these need a script Task type a plugin does not have; the wrappers pass it
  themselves. Only the calls listed in `larp.h` run. The returned task is pinned at once, since the game
  reclaims an unpinned one within frames.
- Version 3, `pad_press`: buttons added to every pad the game reads, as if held.
- Version 4, `pad_axes` (triggers and sticks) and `pad_hold` (buttons and axes the game does not get).
- Version 5, `hold_keys`: the game gets no keyboard while the pads still reach it, so a menu driven by the
  keyboard leaves a controller playing.

`larp.h` has the table, the status codes, the allowed calls with their argument cells, the GameInput
button bits and the panel text format.

## Plugins built with ScriptHook VI's SDK

larp's host also runs plugins made with [ScriptHook VI's SDK](https://github.com/modpapi/scripthook-vi)
(C ABI 1.8, plugins that export `shvi_plugin_load`), beside the ones built against this DLL:

- Scripts, tick callbacks and key handlers work as theirs do.
- Natives are called by name; the names come from `native-names.txt`, and each handler is checked as
  `natives.txt`'s are. A name with nothing behind it returns zeros and is logged once.
- Drawing: `UI_DRAW_RECT` and `UI_DRAW_TEXT` (fonts 0 regular, 1 bold, 2 narrow) are drawn by larp's
  overlay; `UI_DISABLE_MENU_CONTROLS` holds the game's input that frame.
- `script_function_call` goes through larp's `script_call` (the same allowed calls), and
  `script_object_pin` / `script_object_unpin` take and give back the pin of the task it returned.
- Not there: the online guard (larp runs offline), `global_ptr`, entity lists and pointers, statics,
  present callbacks and the HUD text calls. These answer "unsupported" or null.

## Finding things

`LARP_SHVI_PROGRAMS=1` logs which of the game's script programs run, and saves later ones to `dumps\` in
the Script Hook VI folder. Like the native lists, what it saves is made from the game and stays local.

## Build

Needs Rust (edition 2024) on Windows x64.

```
cargo build --release
```

Output: `target\release\ScriptHookVI.dll`, and `ScriptHookVI.dll.lib` to link plugins against.

`cargo test --release` checks the forwarding against a stand-in host.

## License

zlib. See [LICENSE](LICENSE).
