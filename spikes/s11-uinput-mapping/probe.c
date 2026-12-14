// S11 probe: create a uinput pen/touchscreen as the seat user and inject
// absolute coordinates, to answer (a) whether /dev/uinput is usable without a
// udev rule on this system and (b) whether KWin accepts a uinput pen and maps
// its absolute axes over the logical desktop.
//
// Build: gcc -O2 -o probe probe.c
// Run:   ./probe pen|x|y   (absolute coordinates in the device's 0..65535 range)
//
// The device is created, one BTN_TOOL_PEN contact is emitted at the requested
// position and the device is removed again.

#include <fcntl.h>
#include <linux/input.h>
#include <linux/uinput.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static void emit(int fd, int type, int code, int value) {
    struct input_event ev;
    memset(&ev, 0, sizeof ev);
    ev.type = type;
    ev.code = code;
    ev.value = value;
    if (write(fd, &ev, sizeof ev) != (ssize_t)sizeof ev) {
        perror("write");
        exit(1);
    }
}

static void create_abs(int fd, int axis, int min, int max, int resolution) {
    struct uinput_abs_setup setup = {
        .code = (unsigned short)axis,
        .absinfo = {
            .minimum = min,
            .maximum = max,
            .resolution = resolution,
        },
    };
    if (ioctl(fd, UI_ABS_SETUP, &setup) < 0) {
        perror("UI_ABS_SETUP");
        exit(1);
    }
}

int main(int argc, char **argv) {
    if (argc < 4) {
        fprintf(stderr, "usage: %s pen <x> <y> [hold-ms]  (0..65535)\n", argv[0]);
        return 2;
    }
    int x = atoi(argv[2]);
    int y = atoi(argv[3]);

    int fd = open("/dev/uinput", O_WRONLY | O_NONBLOCK);
    if (fd < 0) {
        perror("open /dev/uinput");
        return 1;
    }

    ioctl(fd, UI_SET_EVBIT, EV_KEY);
    ioctl(fd, UI_SET_EVBIT, EV_ABS);
    ioctl(fd, UI_SET_EVBIT, EV_SYN);
    ioctl(fd, UI_SET_KEYBIT, BTN_TOUCH);
    ioctl(fd, UI_SET_KEYBIT, BTN_TOOL_PEN);
    ioctl(fd, UI_SET_KEYBIT, BTN_STYLUS);
    ioctl(fd, UI_SET_PROPBIT, INPUT_PROP_DIRECT);

    ioctl(fd, UI_SET_ABSBIT, ABS_X);
    // libinput rejects a tablet without resolution on X/Y ("missing tablet
    // capabilities: resolution"), so give the axes physical units (100/mm).
    create_abs(fd, ABS_X, 0, 65535, 100);
    ioctl(fd, UI_SET_ABSBIT, ABS_Y);
    create_abs(fd, ABS_Y, 0, 65535, 100);
    ioctl(fd, UI_SET_ABSBIT, ABS_PRESSURE);
    create_abs(fd, ABS_PRESSURE, 0, 4095, 0);
    ioctl(fd, UI_SET_ABSBIT, ABS_TILT_X);
    create_abs(fd, ABS_TILT_X, -9000, 9000, 0);
    ioctl(fd, UI_SET_ABSBIT, ABS_TILT_Y);
    create_abs(fd, ABS_TILT_Y, -9000, 9000, 0);
    ioctl(fd, UI_SET_ABSBIT, ABS_DISTANCE);
    create_abs(fd, ABS_DISTANCE, 0, 100, 0);

    struct uinput_setup setup;
    memset(&setup, 0, sizeof setup);
    snprintf(setup.name, UINPUT_MAX_NAME_SIZE, "libretab-s11-probe");
    setup.id.bustype = BUS_VIRTUAL;
    setup.id.vendor = 0x1209;
    setup.id.product = 0x0001;
    if (ioctl(fd, UI_DEV_SETUP, &setup) < 0) {
        perror("UI_DEV_SETUP");
        return 1;
    }
    if (ioctl(fd, UI_DEV_CREATE) < 0) {
        perror("UI_DEV_CREATE");
        return 1;
    }

    // Let the compositor open the new node before the first event.
    int hold_ms = argc > 4 ? atoi(argv[4]) : 500;
    usleep((useconds_t)hold_ms * 1000);

    struct input_absinfo info;
    if (ioctl(fd, EVIOCGABS(ABS_X), &info) == 0) {
        printf("ABS_X min %d max %d res %d (kernel view)\n", info.minimum, info.maximum,
               info.resolution);
    }

    int pressure = 2048;
    int tilt = 2000;
    emit(fd, EV_KEY, BTN_TOOL_PEN, 1);
    emit(fd, EV_ABS, ABS_X, x);
    emit(fd, EV_ABS, ABS_Y, y);
    emit(fd, EV_ABS, ABS_PRESSURE, pressure);
    emit(fd, EV_ABS, ABS_TILT_X, tilt);
    emit(fd, EV_ABS, ABS_TILT_Y, -tilt);
    emit(fd, EV_ABS, ABS_DISTANCE, 0);
    emit(fd, EV_SYN, SYN_REPORT, 0);
    emit(fd, EV_KEY, BTN_TOUCH, 1);
    emit(fd, EV_SYN, SYN_REPORT, 0);
    usleep(300000);
    emit(fd, EV_KEY, BTN_TOUCH, 0);
    emit(fd, EV_KEY, BTN_TOOL_PEN, 0);
    emit(fd, EV_SYN, SYN_REPORT, 0);

    usleep((useconds_t)hold_ms * 1000);
    if (ioctl(fd, UI_DEV_DESTROY) < 0) {
        perror("UI_DEV_DESTROY");
        return 1;
    }
    close(fd);
    printf("created, injected (%d,%d) with pressure %d tilt %d, destroyed\n", x, y, pressure, tilt);
    return 0;
}
