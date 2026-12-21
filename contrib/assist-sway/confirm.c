#define _POSIX_C_SOURCE 200809L
#include "confirm.h"
#include "live.h"
#include <cairo.h>
#include <drm_fourcc.h>
#include <libudev.h>
#include <linux/input-event-codes.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <wlr/backend/drm.h>
#include <wlr/backend/libinput.h>
#include <wlr/backend/session.h>
#include <wlr/interfaces/wlr_buffer.h>
#include <sway/input/keyboard.h>
#include <sway/input/seat.h>
#include <sway/output.h>
#include <sway/server.h>
#include <sway/tree/root.h>

enum { HEIGHT = 112, DWELL_MS = 750 };

static struct {
	enum { OFF, REVEAL, REVEAL_DOWN, DRAW, PRESENT, READ, APPROVE_DOWN } phase;
	uint64_t epoch, expires, earliest;
	struct wlr_keyboard *device;
	struct sway_seat *seat;
	struct wlr_output *output;
	struct wlr_box box;
	char action[128], target[128];
	struct wlr_scene_buffer *banner;
	struct wl_listener sample, destroy, session;
	bool sampled;
	uint32_t sequence;
} prompt;

// A key pair belongs to the same physical device even if the review is
// cancelled, the keyboard is reconfigured or the seat loses focus meanwhile.
static struct {
	struct wlr_keyboard *device;
	struct wl_listener destroy;
	uint32_t held;
} keys;

static uint64_t now_ms(void) {
	struct timespec now;
	if (clock_gettime(CLOCK_MONOTONIC, &now)) {
		return 0;
	}
	return (uint64_t)now.tv_sec * 1000 + now.tv_nsec / 1000000;
}

static void forget(void) {
	wl_list_remove(&keys.destroy.link);
	memset(&keys, 0, sizeof(keys));
}

static void lost_device(struct wl_listener *listener, void *data) {
	forget();
	if (prompt.phase) {
		assist_invalidate();
	}
}

static bool physical(struct sway_seat *seat, struct wlr_keyboard *device) {
	struct seat_config *sc = seat_get_config(seat);
	if (!sc) {
		sc = seat_get_config_by_name("*");
	}
	if (!sc || sc->keyboard_grouping != KEYBOARD_GROUP_NONE || !device ||
			device->group || !wlr_input_device_is_libinput(&device->base)) {
		return false;
	}
	struct libinput_device *li = wlr_libinput_get_device_handle(&device->base);
	if (!li || libinput_device_keyboard_has_key(li, KEY_F11) != 1 ||
			libinput_device_keyboard_has_key(li, KEY_F12) != 1) {
		return false;
	}
	struct udev_device *udev = libinput_device_get_udev_device(li);
	if (!udev) {
		return false;
	}
	const char *path = udev_device_get_devpath(udev);
	bool ok = path && strncmp(path, "/devices/", 9) == 0 &&
		!strstr(path, "/virtual/");
	udev_device_unref(udev);
	return ok;
}

static bool describe(const struct assist_review *r) {
	char *s = prompt.action;
	size_t size = sizeof(prompt.action);
	int n;
	switch (r->action) {
	case ASSIST_CLICK:
		n = snprintf(s, size, "Primary click");
		break;
	case ASSIST_KEY: {
		char name[16];
		xkb_keysym_t sym = xkb_state_key_get_one_sym(prompt.device->xkb_state, r->key + 8);
		if (!((sym >= XKB_KEY_a && sym <= XKB_KEY_z) ||
				(sym >= XKB_KEY_0 && sym <= XKB_KEY_9) || sym == XKB_KEY_space) ||
				xkb_keysym_get_name(sym, name, sizeof(name)) <= 0) {
			return false;
		}
		n = snprintf(s, size, "Key: %s (evdev %u)", name, r->key);
		break;
	}
	case ASSIST_SCROLL:
		n = snprintf(s, size, "Scroll %s %d steps", r->steps > 0 ? "down" : "up",
			abs(r->steps));
		break;
	case ASSIST_TEXT:
		if (!r->text[0] || r->text[32] ||
				strspn(r->text, "abcdefghijklmnopqrstuvwxyz0123456789 ") != strlen(r->text)) {
			return false;
		}
		n = snprintf(s, size, "Type \"%s\" (%zu chars)", r->text, strlen(r->text));
		break;
	case ASSIST_DRAG:
		n = snprintf(s, size, "Primary drag by (%+d,%+d) pixels", r->dx, r->dy);
		break;
	default:
		return false;
	}
	if (n <= 0 || (size_t)n >= size) {
		return false;
	}
	pid_t pid;
	wl_client_get_credentials(wl_resource_get_client(r->surface->resource), &pid, NULL, NULL);
	n = snprintf(prompt.target, sizeof(prompt.target),
		"Requester PID %d -> target PID %d at (%.17g,%.17g)", r->requester, pid, r->x, r->y);
	return pid > 0 && r->requester > 0 && n > 0 && (size_t)n < sizeof(prompt.target);
}

// Use one opaque RGB buffer. A separately rendered text node could fail to
// upload even though its background made it into the submitted frame.
struct image {
	struct wlr_buffer base;
	cairo_surface_t *surface;
};

static void release(struct wlr_buffer *base) {
	struct image *image = wl_container_of(base, image, base);
	cairo_surface_destroy(image->surface);
	free(image);
}

static bool access_pixels(struct wlr_buffer *base, uint32_t flags,
		void **data, uint32_t *format, size_t *stride) {
	struct image *image = wl_container_of(base, image, base);
	*data = cairo_image_surface_get_data(image->surface);
	*format = DRM_FORMAT_XRGB8888;
	*stride = cairo_image_surface_get_stride(image->surface);
	return !(flags & WLR_BUFFER_DATA_PTR_ACCESS_WRITE);
}

static void end_access(struct wlr_buffer *base) {
}

static const struct wlr_buffer_impl impl = {
	.destroy = release,
	.begin_data_ptr_access = access_pixels,
	.end_data_ptr_access = end_access,
};

static void sampled(struct wl_listener *listener, void *data) {
	struct wlr_scene_output_sample_event *event = data;
	prompt.sampled = event->output->output == prompt.output && !event->direct_scanout;
}

static void lost_banner(struct wl_listener *listener, void *data) {
	wl_list_remove(&prompt.destroy.link);
	wl_list_remove(&prompt.sample.link);
	prompt.banner = NULL;
	if (prompt.phase) {
		assist_invalidate();
	}
}

static bool draw(void) {
	struct image *image = calloc(1, sizeof(*image));
	if (!image) {
		return false;
	}
	int width = prompt.box.width;
	image->surface = cairo_image_surface_create(CAIRO_FORMAT_RGB24, width, HEIGHT);
	cairo_t *cr = cairo_create(image->surface);
	cairo_set_source_rgb(cr, 0.06, 0.09, 0.18);
	cairo_paint(cr);
	cairo_select_font_face(cr, "monospace", CAIRO_FONT_SLANT_NORMAL, CAIRO_FONT_WEIGHT_BOLD);
	cairo_set_font_size(cr, 20);
	const char *lines[] = {
		"SWAY ASSIST | F12 after review approves once; other input cancels",
		prompt.target, prompt.action,
	};
	bool ok = true;
	for (int i = 0; i < 3; ++i) {
		cairo_text_extents_t bounds;
		cairo_text_extents(cr, lines[i], &bounds);
		ok &= bounds.width > 0 && bounds.x_bearing >= -10 &&
			bounds.width + bounds.x_bearing <= width - 24 &&
			bounds.y_bearing >= -24 && bounds.height + bounds.y_bearing <= 7;
		cairo_set_source_rgb(cr, 1, i ? 1 : 0.82, i ? 1 : 0.2);
		cairo_move_to(cr, 12, 30 + 34 * i);
		cairo_show_text(cr, lines[i]);
	}
	ok &= cairo_status(cr) == CAIRO_STATUS_SUCCESS;
	cairo_destroy(cr);
	cairo_surface_flush(image->surface);
	if (!ok || cairo_surface_status(image->surface) != CAIRO_STATUS_SUCCESS) {
		release(&image->base);
		return false;
	}
	wlr_buffer_init(&image->base, &impl, width, HEIGHT);
	prompt.banner = wlr_scene_buffer_create(&root->root_scene->tree, &image->base);
	wlr_buffer_drop(&image->base);
	if (!prompt.banner) {
		return false;
	}
	prompt.destroy.notify = lost_banner;
	wl_signal_add(&prompt.banner->node.events.destroy, &prompt.destroy);
	prompt.sample.notify = sampled;
	wl_signal_add(&prompt.banner->events.output_sample, &prompt.sample);
	wlr_scene_node_set_position(&prompt.banner->node, prompt.box.x, prompt.box.y);
	prompt.phase = DRAW;
	return true;
}

static bool current(uint64_t now) {
	if (!now || now >= prompt.expires || prompt.epoch != assist_epoch() ||
			server.session_lock.lock || !server.session || !server.session->active ||
			!keys.device || root->outputs->length != 1) {
		return false;
	}
	struct sway_output *output = root->outputs->items[0];
	struct wlr_output *wlr = output->wlr_output;
	if (!output->enabled || !wlr || wlr != prompt.output || !wlr->enabled ||
			wlr->transform != WL_OUTPUT_TRANSFORM_NORMAL || wlr->scale < 1 ||
			!wlr_output_is_drm(wlr) || !prompt.banner) {
		return false;
	}
	struct wlr_scene_node *node = &prompt.banner->node;
	if (!node->enabled || node->link.next != &root->root_scene->tree.children) {
		return false;
	}
	// Hardware and software cursors are drawn above the scene.
	struct wlr_output_cursor *cursor;
	wl_list_for_each(cursor, &wlr->cursors, link) {
		double y = cursor->y - cursor->hotspot_y;
		double top = (prompt.box.y - output->ly) * wlr->scale;
		if (cursor->enabled && cursor->visible &&
				y < top + HEIGHT * wlr->scale + 1 && y + cursor->height >= top - 1) {
			return false;
		}
	}
	return true;
}

void assist_confirm_frame_begin(struct wlr_output *output) {
	if (prompt.output == output) {
		prompt.sampled = false;
	}
}

void assist_confirm_frame(struct wlr_output *output, bool committed) {
	if (prompt.phase < DRAW || prompt.output != output) {
		return;
	}
	if (!committed || !current(now_ms())) {
		assist_answer(false);
	} else if (prompt.phase == DRAW && prompt.sampled) {
		prompt.sequence = output->commit_seq;
		prompt.phase = PRESENT;
	}
	prompt.sampled = false;
}

void assist_confirm_present(const struct wlr_output_event_present *event) {
	if (prompt.phase != PRESENT || prompt.output != event->output ||
			prompt.sequence != event->commit_seq) {
		return;
	}
	uint64_t now = now_ms();
	if (!event->presented || !current(now)) {
		assist_answer(false);
		return;
	}
	prompt.earliest = now + DWELL_MS;
	prompt.phase = READ;
}

static void session_changed(struct wl_listener *listener, void *data) {
	assist_invalidate();
	assist_confirm_end();
}

bool assist_confirm_start(const struct assist_review *r) {
	uint64_t now = now_ms();
	if (!r || prompt.phase || keys.device || !now || now >= r->expires_ms ||
			r->epoch != assist_epoch() || server.session_lock.lock ||
			!server.session || !server.session->active || root->outputs->length != 1) {
		return false;
	}
	struct sway_output *output = root->outputs->items[0];
	struct wlr_keyboard *device = wlr_seat_get_keyboard(r->seat->wlr_seat);
	if (!physical(r->seat, device) || device->num_keycodes ||
			!output->enabled || !output->wlr_output ||
			!wlr_output_is_drm(output->wlr_output)) {
		return false;
	}
	struct wlr_box box;
	output_get_box(output, &box);
	double bottom = box.y + box.height;
	int y = r->y < box.y + box.height / 2 ? bottom - HEIGHT : box.y;
	if (box.height < HEIGHT * 2 || !wlr_box_contains_point(&box, r->x, r->y) ||
			!wlr_box_contains_point(&box, r->x + r->dx, r->y + r->dy) ||
			(fmin(r->y, r->y + r->dy) < y + HEIGHT + 1 &&
			fmax(r->y, r->y + r->dy) >= y - 1)) {
		return false;
	}
	prompt.box = (struct wlr_box){box.x, y, box.width, HEIGHT};
	prompt.device = device;
	if (!describe(r)) {
		return false;
	}
	keys.device = device;
	keys.destroy.notify = lost_device;
	wl_signal_add(&device->base.events.destroy, &keys.destroy);
	prompt.epoch = r->epoch;
	prompt.expires = r->expires_ms;
	prompt.earliest = now;
	prompt.output = output->wlr_output;
	prompt.seat = r->seat;
	prompt.session.notify = session_changed;
	wl_signal_add(&server.session->events.active, &prompt.session);
	prompt.phase = REVEAL;
	return true;
}

void assist_confirm_end(void) {
	if (prompt.phase) {
		wl_list_remove(&prompt.session.link);
	}
	prompt.phase = OFF;
	if (prompt.banner) {
		wlr_scene_node_destroy(&prompt.banner->node);
	}
	memset(&prompt, 0, sizeof(prompt));
	if (keys.device && !keys.held) {
		forget();
	}
}

bool assist_confirm_key(struct sway_keyboard *keyboard,
		const struct wlr_keyboard_key_event *event) {
	struct wlr_keyboard *device = keyboard->wlr;
	bool down = event->state == WL_KEYBOARD_KEY_STATE_PRESSED;
	bool paired = keys.device == device && keys.held && keys.held == event->keycode;
	if (paired && !down) {
		keys.held = 0;
		if (!prompt.phase) {
			forget();
		}
	}
	if (!prompt.phase) {
		return paired;
	}
	uint64_t now = now_ms();
	bool expected = prompt.phase == REVEAL || prompt.phase == REVEAL_DOWN;
	uint32_t code = expected ? KEY_F11 : KEY_F12;
	bool press = prompt.phase == REVEAL || prompt.phase == READ;
	bool consume = paired || (device == keys.device && down && !keys.held &&
		(event->keycode == KEY_F11 || event->keycode == KEY_F12));
	if (consume && down) {
		keys.held = event->keycode;
	}
	struct sway_seat_device *sd = keyboard->seat_device;
	if (!consume || paired == down || down != press || event->keycode != code ||
			!now || now < prompt.earliest || now >= prompt.expires ||
			(uint32_t)(now - event->time_msec) > now - prompt.earliest ||
			prompt.epoch != assist_epoch() || server.session_lock.lock ||
			!server.session || !server.session->active || !sd ||
			sd->sway_seat != prompt.seat || sd->input_device->is_virtual ||
			device != wlr_seat_get_keyboard(sd->sway_seat->wlr_seat) ||
			!physical(sd->sway_seat, device) || wlr_keyboard_get_modifiers(device) ||
			device->num_keycodes != (down ? 1 : 0) ||
			(down && device->keycodes[0] != code) || (!expected && !current(now))) {
		assist_answer(false);
	} else if (down) {
		prompt.phase = expected ? REVEAL_DOWN : APPROVE_DOWN;
	} else if (prompt.phase == REVEAL_DOWN) {
		if (!draw() || !current(now)) {
			assist_answer(false);
		}
	} else {
		assist_answer(prompt.phase == APPROVE_DOWN);
	}
	return consume;
}
