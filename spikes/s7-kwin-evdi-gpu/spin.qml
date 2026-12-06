import QtQuick
import QtQuick.Window

// Full-screen animated rectangle used by measure-cpu.sh. A colour animation
// repaints the whole window every frame, so the mirrored evdi output receives
// full-screen damage at the refresh rate (the S1 workload).
Window {
    id: root
    visible: true
    visibility: Window.FullScreen
    color: "black"

    Rectangle {
        anchors.fill: parent
        color: "gray"
        SequentialAnimation on color {
            loops: Animation.Infinite
            ColorAnimation { to: "red"; duration: 1000 }
            ColorAnimation { to: "blue"; duration: 1000 }
            ColorAnimation { to: "gray"; duration: 1000 }
        }
    }
}
