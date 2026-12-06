// Throwaway check for the patched GpuManager::findCompatibleRenderDevice().
// Creates a fake display-only platform DRM device (what evdi looks like) and
// asks the patched GpuManager which render device it would pair with.
#include <QGuiApplication>
#include <QHash>
#include <QObject>
#include <QString>
#include <cstdio>
#include <memory>
#include <sys/types.h>
#include <xf86drm.h>

#define private public
#include "core/gpumanager.h"
#include "core/renderdevice.h"
#undef private

int main(int argc, char **argv)
{
    QGuiApplication app(argc, argv);

    KWin::GpuManager gpu;
    std::printf("render devices:\n");
    for (const auto &device : gpu.renderDevices()) {
        std::printf("  %-40s path=%-16s internal=%d software=%d drm=%d\n",
                    qPrintable(device->name()),
                    qPrintable(device->path()),
                    device->isInternal(),
                    device->isSoftwareDevice(),
                    device->drmDevice() != nullptr);
    }

    drmDevice fake{};
    fake.bustype = DRM_BUS_PLATFORM;
    fake.available_nodes = 1 << DRM_NODE_PRIMARY;

    auto *chosen = gpu.findCompatibleRenderDevice(&fake);
    if (!chosen) {
        std::printf("chosen: nullptr\n");
        return 1;
    }
    std::printf("chosen: %s path=%s internal=%d software=%d\n",
                qPrintable(chosen->name()),
                qPrintable(chosen->path()),
                chosen->isInternal(),
                chosen->isSoftwareDevice());
    return chosen->isSoftwareDevice() ? 2 : 0;
}
