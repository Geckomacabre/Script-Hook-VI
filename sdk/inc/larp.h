/*
 * Script Hook VI SDK: larp's additions for plugins (LarpApi, version 5).
 *
 * larp's Script Hook VI host gives a plugin more than the Script Hook V-style API in main.h when the
 * plugin asks for it: export larp_set_host from your *.asi and the host calls it right after the
 * plugin loads, before any of the title's code runs, with its table. Keep the pointer (the table
 * lives as long as the process) and return 1.
 *
 *     extern "C" __declspec(dllexport) int larp_set_host(const LarpApi *api)
 *     {
 *         if (!api || api->version < 1) return 0;
 *         g_larp = api;
 *         return 1;
 *     }
 *
 * Fields are only ever added at the end, with `size` growing: check `version` (or `size`) before
 * using a field from a later version. A host without the table never calls larp_set_host, so a
 * plugin that wants to run on plain Script Hook VI too must work with g_larp left null.
 *
 * Call these from a plugin script or a tick callback (the title's script thread), as natives.
 */
#pragma once
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* script_call status */
#define LARP_OK            0  /* done */
#define LARP_NOT_READY    -1  /* not from a plugin script's tick, or no script thread took it in 3 s */
#define LARP_UNSUPPORTED  -2  /* not an allowed call, or not this game build: nothing was called */
#define LARP_INVALID      -3  /* a null pointer for cells that were asked for */
#define LARP_FAILED       -4  /* the call ran but did not return (the thread was put back as it was) */

/* script_call program and functions (version 2). Only these run; anything else is LARP_UNSUPPORTED.
 * The game's async creation natives need a script Task type that a plugin does not have; these
 * call the game's own script wrappers, which pass it themselves. The returned task is pinned at
 * once (the game reclaims an unpinned task within frames): hand the pin back with script_unpin. */
#define LARP_NATIVE_PROGRAM 0x48391B87u /* the game's "native" script program */
#define LARP_FN_PED         0x00018247u /* model, position (2), heading, 3 flags, 2 cells, int, flag, 2 cells -> Task (13 cells) */
#define LARP_FN_OBJECT      0x0001BE38u /* model, position (2), 2 flags, 1 cell, 2 flags, int, token -> Task (10 cells) */
#define LARP_FN_VEHICLE     0xFFFFFF01u /* the 96-byte creation request (12 cells), cancellation token -> Task (13 cells) */
#define LARP_FN_BECOME      0xFFFFFF04u /* a person's 16-byte reference (2 cells) -> 1 switched, 2 already the player, 0 refused */
#define LARP_FN_LOOK_FINALIZE 0xFFFFFF05u /* appearance request, token, task type -> Task (13 cells, 3 read) */
#define LARP_FN_LOOK_APPLY  0xFFFFFF06u /* ped (2), appearance request, token, task type -> Task (13 cells, 5 read) */
#define LARP_LOOK_TASK_TYPE 0xF80u      /* the task type to pass to the two LOOK calls */

/* GameInput button bits, for pad_buttons / pad_press / pad_hold. */
#define LARP_PAD_MENU          0x00000001u
#define LARP_PAD_VIEW          0x00000002u
#define LARP_PAD_A             0x00000004u
#define LARP_PAD_B             0x00000008u
#define LARP_PAD_X             0x00000010u
#define LARP_PAD_Y             0x00000020u
#define LARP_PAD_DPAD_UP       0x00000040u
#define LARP_PAD_DPAD_DOWN     0x00000080u
#define LARP_PAD_DPAD_LEFT     0x00000100u
#define LARP_PAD_DPAD_RIGHT    0x00000200u
#define LARP_PAD_LEFT_SHOULDER 0x00000400u
#define LARP_PAD_RIGHT_SHOULDER 0x00000800u
#define LARP_PAD_LEFT_THUMB    0x00001000u
#define LARP_PAD_RIGHT_THUMB   0x00002000u

/* pad_hold axes bits */
#define LARP_AXIS_LEFT_TRIGGER  1u
#define LARP_AXIS_RIGHT_TRIGGER 2u
#define LARP_AXIS_LEFT_STICK    4u
#define LARP_AXIS_RIGHT_STICK   8u

/*
 * Panels (menu_show / hud_show) are text: one row a line. A row's first character is its band:
 * 'H' a head, 'T' a title, 'S' the selected row, 'P' plain, 'R' a rule. Then its spans, each
 * "\x1f" column "\x1e" tone "\x1e" text. A tone is 'h' heading, 't' text, 'd' dim, 'v' value,
 * 'f' fixed, 'n' now, 'l' later, or "#rrggbb". What does not parse is left out. Sending the same
 * text again changes nothing, so a plugin may send it every tick.
 */
typedef struct LarpApi {
    uint32_t version;
    uint32_t size;
    /* Version 1: a mod menu drawn by larp's overlay. */
    void (*menu_show)(const char *rows, uint32_t columns, int32_t right); /* a panel at the left side, or the right */
    void (*menu_hide)(void);
    void (*hud_show)(const char *rows, uint32_t columns); /* a small panel in the bottom right, clear of the map */
    void (*hud_hide)(void);
    void (*hold_input)(int32_t on);   /* 1 each tick the menu is open: the game gets no input; a second without it ends the hold; 0 ends it at once */
    uint32_t (*pad_buttons)(void);    /* the pads' buttons (all pads), read even while input is held */
    /* Version 2: the game's own script wrappers (see LARP_FN_*). The calling script waits a tick or more. */
    int32_t (*script_call)(uint32_t program, uint32_t function, const uint64_t *args, uint32_t argc,
                           uint64_t *ret, uint32_t retc, uint64_t *pin);
    int32_t (*script_unpin)(uint64_t pin);
    /* Version 3: buttons added to every pad the game reads, as if held, until the next call (0 lets
     * go). A press not said again within a second ends. Not reported by pad_buttons. */
    void (*pad_press)(uint32_t buttons);
    /* Version 4. pad_axes: six floats, left trigger, right trigger (0..1), left x, left y, right x,
     * right y (-1..1, up positive); of all pads, the value furthest from rest; read even while held.
     * pad_hold: what of the pads the game does not get (button bits, LARP_AXIS_* bits); said again
     * each tick, a second without it ends the hold, (0, 0) at once. */
    void (*pad_axes)(float *out6);
    void (*pad_hold)(uint32_t buttons, uint32_t axes);
    /* Version 5: 1 each tick: the game gets no keyboard (nor what the keyboard presses on the pads)
     * while the pads still reach it, so a menu driven by the keyboard leaves a controller playing.
     * A second without it ends the hold; 0 ends it at once. */
    void (*hold_keys)(int32_t on);
} LarpApi;

#define LARP_API_VERSION 5

#ifdef __cplusplus
}
#endif
