/*
 * evdi probe for spike S1.
 *
 * Connects an evdi virtual display with a custom EDID, prints the modes the
 * kernel/compositor negotiate, grabs frames and reports throughput and CPU
 * cost. Throwaway code: the real backend lives in crates/libretab-display.
 *
 * Usage: ./probe <edid.bin> [seconds] [frame.ppm]
 *
 * The buffer is BGRA (evdi's native format), which is what the real backend
 * wants as well: FFmpeg converts BGRA -> YUV420P in software today.
 */

#define _POSIX_C_SOURCE 200809L

#include <errno.h>
#include <poll.h>
#include <signal.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#include "evdi_lib.h"

#define MAX_DIRTY_RECTS 64

static volatile sig_atomic_t interrupted = 0;

struct probe {
	evdi_handle handle;
	const char *ppm_path;
	int seconds;

	int buffer_id;
	unsigned char *pixels;
	size_t pixels_len;
	int width;
	int height;
	int stride;

	bool mode_seen;
	unsigned long updates;
	unsigned long frames;
	unsigned long dirty_rects;
	unsigned long dirty_pixels;
	bool wrote_ppm;

	struct timespec started;
	bool started_set;
};

static void on_signal(int sig)
{
	(void)sig;
	interrupted = 1;
}

static double elapsed_seconds(const struct timespec *from)
{
	struct timespec now;
	clock_gettime(CLOCK_MONOTONIC, &now);
	return (double)(now.tv_sec - from->tv_sec) +
	       (double)(now.tv_nsec - from->tv_nsec) / 1e9;
}

static double cpu_seconds(void)
{
	struct timespec ts;
	clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &ts);
	return (double)ts.tv_sec + (double)ts.tv_nsec / 1e9;
}

static void write_ppm(struct probe *p)
{
	FILE *f = fopen(p->ppm_path, "wb");
	if (!f) {
		fprintf(stderr, "probe: cannot open %s: %s\n", p->ppm_path,
			strerror(errno));
		return;
	}
	fprintf(f, "P6\n%d %d\n255\n", p->width, p->height);
	for (int y = 0; y < p->height; y++) {
		const unsigned char *row = p->pixels + (size_t)y * p->stride;
		for (int x = 0; x < p->width; x++) {
			const unsigned char *px = row + (size_t)x * 4;
			/* evdi hands us BGRA; PPM wants RGB. */
			unsigned char rgb[3] = { px[2], px[1], px[0] };
			fwrite(rgb, 1, 3, f);
		}
	}
	fclose(f);
	printf("probe: wrote %s (%dx%d)\n", p->ppm_path, p->width, p->height);
}

static void pump(struct probe *p);

static void register_buffer(struct probe *p)
{
	if (p->pixels) {
		evdi_unregister_buffer(p->handle, p->buffer_id);
		free(p->pixels);
		p->pixels = NULL;
	}

	p->stride = p->width * 4;
	p->pixels_len = (size_t)p->stride * p->height;
	p->pixels = calloc(1, p->pixels_len);
	if (!p->pixels) {
		fprintf(stderr, "probe: out of memory for %dx%d\n", p->width,
			p->height);
		exit(EXIT_FAILURE);
	}

	struct evdi_buffer buffer = {
		.id = 0,
		.buffer = p->pixels,
		.width = p->width,
		.height = p->height,
		.stride = p->stride,
		.rects = NULL,
		.rect_count = 0,
	};
	evdi_register_buffer(p->handle, buffer);
	p->buffer_id = 0;
	printf("probe: registered buffer %dx%d (stride %d, %.1f MiB)\n",
	       p->width, p->height, p->stride,
	       (double)p->pixels_len / (1024.0 * 1024.0));
	pump(p);
}

static void on_mode_changed(struct evdi_mode mode, void *user_data)
{
	struct probe *p = user_data;
	printf("probe: mode changed: %dx%d@%d, %d bpp, pixel_format 0x%x\n",
	       mode.width, mode.height, mode.refresh_rate, mode.bits_per_pixel,
	       mode.pixel_format);

	p->width = mode.width;
	p->height = mode.height;
	p->mode_seen = true;
	register_buffer(p);
}

static void on_dpms(int dpms_mode, void *user_data)
{
	(void)user_data;
	printf("probe: dpms mode %d\n", dpms_mode);
}

static void pump(struct probe *p);

static void grab_once(struct probe *p)
{
	struct evdi_rect rects[MAX_DIRTY_RECTS];
	int count = MAX_DIRTY_RECTS;

	evdi_grab_pixels(p->handle, rects, &count);
	if (count > 0) {
		p->frames++;
		p->dirty_rects += (unsigned long)count;
		for (int i = 0; i < count; i++) {
			long w = rects[i].x2 - rects[i].x1;
			long h = rects[i].y2 - rects[i].y1;
			if (w > 0 && h > 0) {
				p->dirty_pixels += (unsigned long)(w * h);
			}
		}
		if (!p->wrote_ppm && p->ppm_path) {
			write_ppm(p);
			p->wrote_ppm = true;
		}
	}
}

/*
 * evdi wants the client to keep a request outstanding: after grabbing a
 * buffer, ask for the next update immediately. request_update() returning
 * true means the pixels are ready now, so grab and ask again.
 */
static void pump(struct probe *p)
{
	if (p->buffer_id < 0) {
		return;
	}
	/* Bounded so a pathological driver cannot recurse forever. */
	for (int i = 0; i < 64; i++) {
		if (!evdi_request_update(p->handle, p->buffer_id)) {
			return;
		}
		grab_once(p);
	}
}

static void on_update_ready(int buffer_to_be_updated, void *user_data)
{
	struct probe *p = user_data;

	(void)buffer_to_be_updated;
	p->updates++;
	grab_once(p);
	pump(p);
}

static evdi_handle open_device(void)
{
	for (int i = 0; i < 64; i++) {
		if (evdi_check_device(i) == AVAILABLE) {
			evdi_handle handle = evdi_open(i);
			if (handle != EVDI_INVALID_HANDLE) {
				printf("probe: opened card%d\n", i);
				return handle;
			}
		}
	}

	/* No free node: ask the module for one. Needs write access to
	 * /sys/devices/evdi/add, which is root-only by default. */
	evdi_handle handle = evdi_open_attached_to(NULL);
	if (handle != EVDI_INVALID_HANDLE) {
		printf("probe: created and opened a new evdi node\n");
		return handle;
	}
	return EVDI_INVALID_HANDLE;
}

static unsigned char *read_file(const char *path, size_t *len)
{
	FILE *f = fopen(path, "rb");
	if (!f) {
		fprintf(stderr, "probe: cannot open %s: %s\n", path,
			strerror(errno));
		return NULL;
	}
	if (fseek(f, 0, SEEK_END) != 0) {
		fclose(f);
		return NULL;
	}
	long size = ftell(f);
	if (size <= 0) {
		fclose(f);
		return NULL;
	}
	rewind(f);
	unsigned char *data = malloc((size_t)size);
	if (!data || fread(data, 1, (size_t)size, f) != (size_t)size) {
		fprintf(stderr, "probe: cannot read %s\n", path);
		free(data);
		fclose(f);
		return NULL;
	}
	fclose(f);
	*len = (size_t)size;
	return data;
}

int main(int argc, char **argv)
{
	if (argc < 2) {
		fprintf(stderr, "usage: %s <edid.bin> [seconds] [frame.ppm]\n",
			argv[0]);
		return EXIT_FAILURE;
	}

	size_t edid_len = 0;
	unsigned char *edid = read_file(argv[1], &edid_len);
	if (!edid) {
		return EXIT_FAILURE;
	}

	struct probe p = {
		.seconds = argc > 2 ? atoi(argv[2]) : 10,
		.ppm_path = argc > 3 ? argv[3] : NULL,
		.buffer_id = -1,
	};
	if (p.seconds <= 0) {
		p.seconds = 10;
	}

	signal(SIGINT, on_signal);
	signal(SIGTERM, on_signal);

	struct evdi_lib_version version;
	evdi_get_lib_version(&version);
	printf("probe: libevdi %d.%d.%d, EDID %zu bytes\n", version.version_major,
	       version.version_minor, version.version_patchlevel, edid_len);

	p.handle = open_device();
	if (p.handle == EVDI_INVALID_HANDLE) {
		fprintf(stderr,
			"probe: no evdi device available (is the module loaded, and is this user allowed to add one?)\n");
		free(edid);
		return EXIT_FAILURE;
	}

	struct evdi_event_context events = {
		.dpms_handler = on_dpms,
		.mode_changed_handler = on_mode_changed,
		.update_ready_handler = on_update_ready,
		.user_data = &p,
	};

	/* 2000x1200@60: 240 MPixel/s. Generous limits so the kernel is not the
	 * bottleneck; the real backend will use the negotiated mode. */
	evdi_connect2(p.handle, edid, (unsigned int)edid_len, 2000u * 1200u,
		      2000u * 1200u * 60u);
	free(edid);
	printf("probe: connected, running for %d s\n", p.seconds);

	/* The compositor may take a while to pick the output up, so the clock
	 * starts at connect, not at the first mode change. */
	clock_gettime(CLOCK_MONOTONIC, &p.started);
	p.started_set = true;
	struct timespec deadline = p.started;
	deadline.tv_sec += p.seconds;

	double cpu_before = cpu_seconds();
	int fd = evdi_get_event_ready(p.handle);
	bool timed_out = false;

	for (;;) {
		struct timespec now;
		clock_gettime(CLOCK_MONOTONIC, &now);
		if (interrupted || now.tv_sec > deadline.tv_sec ||
		    (now.tv_sec == deadline.tv_sec &&
		     now.tv_nsec >= deadline.tv_nsec)) {
			break;
		}
		struct pollfd pfd = { .fd = fd, .events = POLLIN };
		int ready = poll(&pfd, 1, 200);
		if (ready < 0) {
			if (errno == EINTR) {
				continue;
			}
			fprintf(stderr, "probe: poll failed: %s\n", strerror(errno));
			break;
		}
		if (ready == 0) {
			timed_out = true;
			continue;
		}
		evdi_handle_events(p.handle, &events);
	}
	double cpu_after = cpu_seconds();
	double wall = p.started_set ? elapsed_seconds(&p.started) : 0.0;

	if (!p.mode_seen) {
		fprintf(stderr,
			"probe: connected but no mode was set; the compositor probably did not enable the output\n");
	}
	if (timed_out) {
		printf("probe: note: poll() timed out at least once (idle desktop or no updates)\n");
	}

	printf("probe: %.2f s, %lu updates, %lu frames with pixels, %.1f fps\n",
	       wall, p.updates, p.frames, wall > 0 ? (double)p.frames / wall : 0.0);
	printf("probe: dirty rects %lu (avg %.1f/frame)\n", p.dirty_rects,
	       p.frames ? (double)p.dirty_rects / (double)p.frames : 0.0);
	if (p.width > 0 && p.height > 0) {
		double full = (double)p.width * (double)p.height;
		printf("probe: dirty pixels %lu (avg %.1f%% of a frame)\n",
		       p.dirty_pixels,
		       p.frames ? (double)p.dirty_pixels * 100.0 /
					  ((double)p.frames * full)
				: 0.0);
	}
	printf("probe: cpu %.3f s total, %.3f ms/frame, %.1f%% of one core\n",
	       cpu_after - cpu_before,
	       p.frames ? (cpu_after - cpu_before) * 1000.0 / (double)p.frames
			: 0.0,
	       wall > 0 ? (cpu_after - cpu_before) * 100.0 / wall : 0.0);

	if (p.pixels) {
		evdi_unregister_buffer(p.handle, p.buffer_id);
		free(p.pixels);
	}
	evdi_disconnect(p.handle);
	evdi_close(p.handle);
	printf("probe: disconnected\n");
	return p.mode_seen ? EXIT_SUCCESS : EXIT_FAILURE;
}
