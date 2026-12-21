#ifndef ASSIST_SWAY_CONFIRM_H
#define ASSIST_SWAY_CONFIRM_H

#include <stdbool.h>

struct assist_review;
struct sway_keyboard;
struct wlr_keyboard_key_event;
struct wlr_output;
struct wlr_output_event_present;

bool assist_confirm_start(const struct assist_review *review);
void assist_confirm_end(void);
void assist_answer(bool approved);

bool assist_confirm_key(struct sway_keyboard *keyboard,
		const struct wlr_keyboard_key_event *event);
void assist_confirm_frame_begin(struct wlr_output *output);
void assist_confirm_frame(struct wlr_output *output, bool committed);
void assist_confirm_present(const struct wlr_output_event_present *event);

#endif
