/*
 * Script Hook VI SDK: the plugin API, in the manner of Script Hook V's main.h.
 *
 * Build a plugin as a DLL named *.asi and put it in the scripts\ subfolder of larp's Script Hook VI
 * folder (where ScriptHookVI.dll is). Link against ScriptHookVI.dll.lib (the import library cargo
 * builds next to the DLL), or bind the exports at runtime with GetModuleHandleA("ScriptHookVI.dll")
 * + GetProcAddress (the DLL is loaded before any plugin).
 *
 * In DllMain (DLL_PROCESS_ATTACH): scriptRegister(hModule, ScriptMain). ScriptMain runs as a
 * script on the title's script thread; it loops and calls scriptWait(0) (or a delay in ms) to give
 * the frame back. Natives may only be called from a script (from ScriptMain and what it calls) or
 * a tick callback; outside those they are refused and return zeros.
 *
 * Natives: nativeInit(hash); nativePush64(arg) per 64-bit argument slot; nativeCall() returns the
 * return slots. On this title an entity and a vector each take TWO slots (push both, read both);
 * models are 64-bit hashes. A float goes in the low 32 bits of a slot. invoke<> below does the
 * pushing for plain 64-bit arguments.
 *
 * Names and signatures of natives are not part of this SDK: keep your own natives header next to
 * your plugin (anything made from the game stays local).
 */
#pragma once
#include <windows.h>
#include <stdint.h>
#include <string.h>

#ifdef __cplusplus
extern "C" {
#endif

#define SHVI_IMPORT __declspec(dllimport)

/* Scripts */
SHVI_IMPORT void scriptRegister(HMODULE module, void (*LP_SCRIPT_MAIN)(void));
SHVI_IMPORT void scriptUnregister(HMODULE module);
SHVI_IMPORT void scriptWait(DWORD time);

/* Tick callbacks: called once a frame on the title's script thread, natives allowed. A tick callback
 * returns; it must not call scriptWait. Needs shviApiVersion() >= 2. */
SHVI_IMPORT void scriptRegisterTick(HMODULE module, void (*LP_TICK)(void));
SHVI_IMPORT void scriptUnregisterTick(HMODULE module);

/* Keyboard: key = virtual-key code; called on the script thread once per change, while the game's
 * window is in front. */
typedef void (*KeyboardHandler)(DWORD key, WORD repeats, BYTE scanCode, BOOL isExtended, BOOL isWithAlt,
                                BOOL wasDownBefore, BOOL isUpNow);
SHVI_IMPORT void keyboardHandlerRegister(KeyboardHandler handler);
SHVI_IMPORT void keyboardHandlerUnregister(KeyboardHandler handler);

/* Natives */
SHVI_IMPORT void nativeInit(uint64_t hash);
SHVI_IMPORT void nativePush64(uint64_t val);
SHVI_IMPORT uint64_t *nativeCall(void);
/* nativeInit + one nativePush64 per slot + nativeCall in one call; null if count > 32.
 * Needs shviApiVersion() >= 2. */
SHVI_IMPORT uint64_t *nativeInvoke(uint64_t hash, const uint64_t *args, uint32_t count);

/* Misc */
SHVI_IMPORT const char *getGameBuild(void); /* the title build, e.g. "b99f876b74d4a77f" */
SHVI_IMPORT uint32_t shviApiVersion(void);  /* 2 */
SHVI_IMPORT void shviLog(const char *text); /* a line in larp's log */

#ifdef __cplusplus
}

template <typename T> static inline uint64_t shvi_slot(T v) {
    static_assert(sizeof(T) <= 8, "one 64-bit slot per argument; push entities and vectors as two");
    uint64_t s = 0;
    memcpy(&s, &v, sizeof(T));
    return s;
}

/* invoke<R>(hash, args...): R is read from the first return slot(s). */
template <typename R, typename... Args> static inline R invoke(uint64_t hash, Args... args) {
    nativeInit(hash);
    (nativePush64(shvi_slot(args)), ...);
    uint64_t *r = nativeCall();
    R out;
    memcpy(&out, r, sizeof(R));
    return out;
}
template <typename... Args> static inline void invoke_void(uint64_t hash, Args... args) {
    nativeInit(hash);
    (nativePush64(shvi_slot(args)), ...);
    nativeCall();
}
#endif
