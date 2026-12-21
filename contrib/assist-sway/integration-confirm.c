
// Appended only to the private compositor test build by integration.sh.
#include <assert.h>
#include <wlr/interfaces/wlr_keyboard.h>

static bool early;
static void fixture_tap(uint32_t code) {
	struct wlr_keyboard *device = keys.device;
	struct wlr_keyboard_key_event event = {
		.time_msec = now_ms(),
		.keycode = code,
		.state = WL_KEYBOARD_KEY_STATE_PRESSED,
		.update_state = true,
	};
	wlr_keyboard_notify_key(device, &event);
	if (code == KEY_F12 && !early) {
		assert(prompt.phase == APPROVE_DOWN);
	}
	event.state = WL_KEYBOARD_KEY_STATE_RELEASED;
	wlr_keyboard_notify_key(device, &event);
}

static struct wl_event_source *fixture_timer;
static int fixture_step(void *data) {
	if (prompt.phase == REVEAL) {
		fixture_tap(KEY_F11);
		assert(prompt.phase == DRAW);
		assert(wl_event_source_timer_update(fixture_timer, 30) == 0);
	} else if (prompt.phase == DRAW || prompt.phase == PRESENT) {
		assert(wl_event_source_timer_update(fixture_timer, 20) == 0);
	} else if (!early && prompt.phase == READ && now_ms() < prompt.earliest) {
		assert(wl_event_source_timer_update(fixture_timer, DWELL_MS) == 0);
	} else {
		assert(prompt.phase == READ && prompt.banner && keys.device);
		assert(early || now_ms() >= prompt.earliest);
		assert(current(now_ms()));
		fixture_tap(KEY_F12);
		assert(!prompt.phase && !keys.device);
		fprintf(stderr, "Headless output presented the banner before a %s F12 pair.\n",
			early ? "premature" : "delayed");
		wl_event_source_remove(fixture_timer);
		fixture_session = NULL;
	}
	return 0;
}

bool fixture_reveal(const struct assist_review *review) {
	static struct wlr_session session;
	assert(!server.session && !fixture_session);
	session.active = true;
	wl_signal_init(&session.events.active);
	fixture_session = &session;
	early = review->proposal == 2;
	assert(assist_confirm_start(review));
	fixture_timer = wl_event_loop_add_timer(server.wl_event_loop, fixture_step, NULL);
	return fixture_timer && !wl_event_source_timer_update(fixture_timer, 30);
}
