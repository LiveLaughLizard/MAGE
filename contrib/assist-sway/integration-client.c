// A normal Wayland client. It knows nothing about the guard or authority.
#define _GNU_SOURCE
#include <assert.h>
#include <linux/input-event-codes.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>
#include "xdg-shell.h"

static struct wl_compositor *compositor;
static struct wl_shm *shm;
static struct xdg_wm_base *wm;
static struct wl_surface *surface;
static bool entered, configured;
static unsigned int buttons, frames;
static bool wheel, discrete, scrolled, framed, focused;
static unsigned int keys;
static wl_fixed_t origin_x, origin_y;
static int motions, motion_frames;

static void enter(void *data, struct wl_pointer *pointer, uint32_t serial,
		struct wl_surface *target, wl_fixed_t x, wl_fixed_t y) {
	assert(target == surface);
	entered = true;
	origin_x = x;
	origin_y = y;
}

static void motion(void *data, struct wl_pointer *pointer, uint32_t time,
		wl_fixed_t x, wl_fixed_t y) {
	if (!buttons) {
		origin_x = x;
		origin_y = y;
		return;
	}
	assert(buttons == frames && motion_frames == motions);
	++motions;
	if (buttons == 3) {
		assert(motions <= 24 && x == origin_x + wl_fixed_from_int(motions));
		assert(y == origin_y - wl_fixed_from_double(motions * 0.5));
	} else {
		assert(buttons == 4 && motions == 25 && x == origin_x && y == origin_y);
	}
}

static void button(void *data, struct wl_pointer *pointer, uint32_t serial,
		uint32_t time, uint32_t code, uint32_t state) {
	assert(entered && code == BTN_LEFT && buttons == frames && buttons < 4);
	assert(state == (buttons % 2 ? WL_POINTER_BUTTON_STATE_RELEASED : WL_POINTER_BUTTON_STATE_PRESSED));
	assert(buttons < 2 || keys == 12);
	assert(buttons != 3 || motion_frames == 24);
	++buttons;
}

static void frame(void *data, struct wl_pointer *pointer) {
	frames = buttons;
	motion_frames = motions;
	framed = scrolled;
}

static void source(void *data, struct wl_pointer *pointer, uint32_t type) {
	assert(!wheel && type == WL_POINTER_AXIS_SOURCE_WHEEL);
	wheel = true;
}

static void steps(void *data, struct wl_pointer *pointer, uint32_t axis, int32_t value) {
	assert(!discrete && axis == WL_POINTER_AXIS_VERTICAL_SCROLL && value == -10);
	discrete = true;
}

static void scroll(void *data, struct wl_pointer *pointer, uint32_t time,
		uint32_t axis, wl_fixed_t value) {
	assert(entered && frames == 2 && !scrolled && discrete && wheel);
	assert(axis == WL_POINTER_AXIS_VERTICAL_SCROLL && value == wl_fixed_from_int(-150));
	scrolled = true;
}

static const struct wl_pointer_listener listener = {
	.enter = enter, .motion = motion, .button = button, .frame = frame,
	.axis_source = source, .axis_discrete = steps, .axis = scroll,
};

static void keymap(void *data, struct wl_keyboard *keyboard, uint32_t format,
		int32_t fd, uint32_t size) {
	close(fd);
}

static void focus(void *data, struct wl_keyboard *keyboard, uint32_t serial,
		struct wl_surface *target, struct wl_array *held) {
	assert(target == surface && !held->size);
	focused = true;
}

static void modifiers(void *data, struct wl_keyboard *keyboard, uint32_t serial,
		uint32_t depressed, uint32_t latched, uint32_t locked, uint32_t group) {
	assert(!depressed && !latched && !locked);
}

static void repeat(void *data, struct wl_keyboard *keyboard, int32_t rate, int32_t delay) {}

static void key(void *data, struct wl_keyboard *keyboard, uint32_t serial,
		uint32_t time, uint32_t code, uint32_t state) {
	static const uint32_t expected[] = { KEY_A, KEY_A, KEY_Z, KEY_SPACE, KEY_0, KEY_9 };
	assert(focused && framed && keys < 12 && code == expected[keys / 2]);
	assert(state == (keys % 2 ? WL_KEYBOARD_KEY_STATE_RELEASED : WL_KEYBOARD_KEY_STATE_PRESSED));
	++keys;
}

static const struct wl_keyboard_listener keyboard_listener = {
	.keymap = keymap, .enter = focus, .key = key, .modifiers = modifiers, .repeat_info = repeat,
};

static void capabilities(void *data, struct wl_seat *seat, uint32_t caps) {
	if (caps & WL_SEAT_CAPABILITY_POINTER) {
		wl_pointer_add_listener(wl_seat_get_pointer(seat), &listener, NULL);
	}
	if (caps & WL_SEAT_CAPABILITY_KEYBOARD) {
		wl_keyboard_add_listener(wl_seat_get_keyboard(seat), &keyboard_listener, NULL);
	}
}

static void name(void *data, struct wl_seat *seat, const char *name) {}
static const struct wl_seat_listener seats = { .capabilities = capabilities, .name = name };

static void global(void *data, struct wl_registry *registry, uint32_t id,
		const char *interface, uint32_t version) {
	if (!strcmp(interface, "wl_compositor")) {
		compositor = wl_registry_bind(registry, id, &wl_compositor_interface, 1);
	} else if (!strcmp(interface, "wl_shm")) {
		shm = wl_registry_bind(registry, id, &wl_shm_interface, 1);
	} else if (!strcmp(interface, "xdg_wm_base")) {
		wm = wl_registry_bind(registry, id, &xdg_wm_base_interface, 1);
	} else if (!strcmp(interface, "wl_seat")) {
		struct wl_seat *seat = wl_registry_bind(registry, id, &wl_seat_interface, 5);
		wl_seat_add_listener(seat, &seats, NULL);
	}
}

static void configure(void *data, struct xdg_surface *xdg, uint32_t serial) {
	xdg_surface_ack_configure(xdg, serial);
	configured = true;
}

static void resize(void *data, struct xdg_toplevel *top, int32_t width,
		int32_t height, struct wl_array *states) {
	if (width > 0 && height > 0) {
		int *size = data;
		size[0] = width;
		size[1] = height;
	}
}

int main(void) {
	struct wl_display *display = wl_display_connect(NULL);
	assert(display);
	struct wl_registry *registry = wl_display_get_registry(display);
	const struct wl_registry_listener globals = { .global = global };
	wl_registry_add_listener(registry, &globals, NULL);
	assert(wl_display_roundtrip(display) >= 0 && compositor && wm && shm);
	surface = wl_compositor_create_surface(compositor);
	struct xdg_surface *xdg = xdg_wm_base_get_xdg_surface(wm, surface);
	const struct xdg_surface_listener config = { .configure = configure };
	xdg_surface_add_listener(xdg, &config, NULL);
	struct xdg_toplevel *top = xdg_surface_get_toplevel(xdg);
	const struct xdg_toplevel_listener sizes = { .configure = resize };
	int size[] = {1280, 720};
	xdg_toplevel_add_listener(top, &sizes, size);
	wl_surface_commit(surface);
	while (!configured) {
		assert(wl_display_dispatch(display) >= 0);
	}
	int fd = memfd_create("window", MFD_CLOEXEC);
	int bytes = size[0] * size[1] * 4;
	assert(fd >= 0 && !ftruncate(fd, bytes));
	struct wl_shm_pool *pool = wl_shm_create_pool(shm, fd, bytes);
	close(fd);
	struct wl_buffer *buffer = wl_shm_pool_create_buffer(pool, 0, size[0], size[1],
		size[0] * 4, WL_SHM_FORMAT_XRGB8888);
	wl_surface_attach(surface, buffer, 0, 0);
	wl_surface_commit(surface);
	if (getenv("MAGE_TEST_PORTAL")) {
		while (frames < 2) {
			assert(wl_display_dispatch(display) >= 0);
		}
		assert(wl_display_roundtrip(display) >= 0 && buttons == 2 && !keys && !scrolled);
		wl_display_disconnect(display);
		puts("Portal delivered one framed click to the XDG window.");
		return 0;
	}
	while (motion_frames < 25) {
		assert(wl_display_dispatch(display) >= 0);
	}
	assert(wl_display_roundtrip(display) >= 0 && buttons == 4);
	wl_display_disconnect(display);
	puts("Native XDG window received framed click, scroll, key, text, drag and unpressed return.");
}
