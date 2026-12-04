// Spike S5: capture a real monitor through the XDG portal + PipeWire.
//
// Throwaway probe. It opens `org.freedesktop.portal.ScreenCast`, asks for a
// single monitor, connects to the returned PipeWire node and measures what the
// compositor actually delivers: format, stride, size, frame pacing, damage
// metadata and CPU cost. It also writes the first full frame as raw BGRA for
// inspection.
//
// Run with a compositor session (KDE Plasma on Wayland). The portal shows its
// screen picker; choose the laptop panel and click Share. Pass
// `LIBRETAB_SC5_TOKEN` to reuse a restore token from a previous run and skip
// the picker.
//
// See README.md for the questions this answers.

use std::cell::RefCell;
use std::os::fd::OwnedFd;
use std::rc::Rc;
use std::time::{Duration, Instant};

use ashpd::desktop::{
    screencast::{
        CursorMode, Screencast, SelectSourcesOptions, SourceType, Stream as PortalStream,
    },
    PersistMode,
};
use pipewire as pw;
use pw::spa;

/// How long to sample after the stream starts.
const SAMPLE_SECONDS: u64 = 15;

/// Where to drop the first full frame, for visual inspection.
const FRAME_PATH: &str = "/tmp/opencode/s5-frame.bgra";

struct Stats {
    started: Instant,
    last_host: Option<Instant>,
    last_pts_ns: Option<i64>,
    last_fingerprint: Option<u64>,
    frames: u64,
    damaged: u64,
    undamaged: u64,
    changed: u64,
    unchanged: u64,
    interval_us: Vec<u64>,
    pts_interval_us: Vec<i64>,
    format: Option<spa::param::video::VideoInfoRaw>,
    stride: i32,
    size: usize,
    offset: u32,
    saved: bool,
    cpu_start: f64,
}

impl Stats {
    fn new() -> Self {
        Self {
            started: Instant::now(),
            last_host: None,
            last_pts_ns: None,
            last_fingerprint: None,
            frames: 0,
            damaged: 0,
            undamaged: 0,
            changed: 0,
            unchanged: 0,
            interval_us: Vec::new(),
            pts_interval_us: Vec::new(),
            format: None,
            stride: 0,
            size: 0,
            offset: 0,
            saved: false,
            cpu_start: cpu_seconds(),
        }
    }
}

struct UserData {
    stats: Rc<RefCell<Stats>>,
    format: spa::param::video::VideoInfoRaw,
}

async fn open_portal() -> ashpd::Result<(PortalStream, OwnedFd, Option<String>)> {
    let proxy = Screencast::new().await?;
    let session = proxy.create_session(Default::default()).await?;
    let token = std::env::var("LIBRETAB_SC5_TOKEN").ok();
    proxy
        .select_sources(
            &session,
            SelectSourcesOptions::default()
                .set_cursor_mode(CursorMode::HIDDEN)
                .set_sources(SourceType::MONITOR)
                .set_multiple(false)
                .set_restore_token(token.as_deref())
                // Persist so the next run can skip the picker if the token is
                // passed back in.
                .set_persist_mode(PersistMode::ExplicitlyRevoked),
        )
        .await?;

    let response = proxy
        .start(&session, None, Default::default())
        .await?
        .response()?;
    let restore_token = response.restore_token().map(str::to_owned);
    let stream = response
        .streams()
        .first()
        .expect("no stream found / selected")
        .to_owned();
    let fd = proxy
        .open_pipe_wire_remote(&session, Default::default())
        .await?;
    Ok((stream, fd, restore_token))
}

/// Cheap content fingerprint: sample ~4096 bytes spread over the frame. Good
/// enough to tell "the compositor keeps sending the same picture" from "the
/// picture changed", without hashing 9 MB per frame.
fn fingerprint(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let step = (bytes.len() / 4096).max(1);
    for &byte in bytes.iter().step_by(step) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn cpu_seconds() -> f64 {
    // /proc/self/stat fields 14 and 15 are utime and stime in clock ticks.
    // `comm` (field 2) may contain spaces, so split after its closing ')'.
    let Ok(text) = std::fs::read_to_string("/proc/self/stat") else {
        return 0.0;
    };
    let Some((_, rest)) = text.rsplit_once(')') else {
        return 0.0;
    };
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let utime: u64 = fields.get(11).and_then(|v| v.parse().ok()).unwrap_or(0);
    let stime: u64 = fields.get(12).and_then(|v| v.parse().ok()).unwrap_or(0);
    // Linux defaults to 100 ticks per second on every mainstream config.
    (utime + stime) as f64 / 100.0
}

fn percentile(values: &[u64], percent: usize) -> u64 {
    if values.is_empty() {
        return 0;
    }
    let index = (values.len() * percent / 100).min(values.len() - 1);
    values[index]
}

fn start_streaming(node_id: u32, fd: OwnedFd) -> Result<(), pw::Error> {
    pw::init();

    let mainloop = pw::main_loop::MainLoopBox::new(None)?;
    let context = pw::context::ContextBox::new(mainloop.loop_(), None)?;
    let core = context.connect_fd(fd, None)?;

    let stats = Rc::new(RefCell::new(Stats::new()));
    let user_data = UserData {
        stats: Rc::clone(&stats),
        format: Default::default(),
    };

    let stream = pw::stream::StreamBox::new(
        &core,
        "libretab-s5",
        pw::properties::properties! {
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
        },
    )?;

    let _listener = stream
        .add_local_listener_with_user_data(user_data)
        .state_changed(|_, _, old, new| {
            println!("pipewire state: {old:?} -> {new:?}");
        })
        .param_changed(|_, user_data, id, param| {
            let Some(param) = param else {
                return;
            };
            if id != pw::spa::param::ParamType::Format.as_raw() {
                return;
            }
            let Ok((media_type, media_subtype)) =
                pw::spa::param::format_utils::parse_format(param)
            else {
                return;
            };
            if media_type != pw::spa::param::format::MediaType::Video
                || media_subtype != pw::spa::param::format::MediaSubtype::Raw
            {
                return;
            }
            if user_data.format.parse(param).is_ok() {
                let mut stats = user_data.stats.borrow_mut();
                stats.format = Some(user_data.format);
                let format = user_data.format;
                println!(
                    "negotiated: {:?} {}x{} stride? framerate {}/{}",
                    format.format(),
                    format.size().width,
                    format.size().height,
                    format.framerate().num,
                    format.framerate().denom,
                );
            }
        })
        .process(|stream, user_data| {
            let Some(mut buffer) = stream.dequeue_buffer() else {
                return;
            };
            let host = Instant::now();

            // Read metadata before the mutable data borrow.
            let header = buffer
                .find_meta::<spa::buffer::meta::MetaHeader>()
                .map(|h| (h.pts(), h.seq()));
            let has_damage = buffer
                .find_meta::<spa::buffer::meta::MetaVideoDamage>()
                .is_some();
            let damage_regions = buffer
                .find_meta::<spa::buffer::meta::MetaVideoDamage>()
                .map(|d| d.iter().count())
                .unwrap_or(0);

            let datas = buffer.datas_mut();
            let Some(data) = datas.first_mut() else {
                return;
            };
            let stride = data.chunk().stride();
            let offset = data.chunk().offset();
            let size = data.chunk().size() as usize;
            let Some(bytes) = data.data() else {
                return;
            };
            let end = (offset as usize + size).min(bytes.len());
            let pixels = &bytes[offset as usize..end];
            let print = fingerprint(pixels);

            let mut stats = user_data.stats.borrow_mut();
            stats.frames += 1;
            if has_damage {
                stats.damaged += 1;
            } else {
                stats.undamaged += 1;
            }
            match stats.last_fingerprint {
                Some(previous) if previous == print => stats.unchanged += 1,
                _ => stats.changed += 1,
            }
            stats.last_fingerprint = Some(print);

            if let Some(previous) = stats.last_host {
                stats
                    .interval_us
                    .push(host.duration_since(previous).as_micros() as u64);
            }
            stats.last_host = Some(host);

            if let Some((pts_ns, _seq)) = header {
                if pts_ns >= 0 {
                    if let Some(previous) = stats.last_pts_ns {
                        stats.pts_interval_us.push((pts_ns - previous) / 1000);
                    }
                    stats.last_pts_ns = Some(pts_ns);
                }
            }

            stats.stride = stride;
            stats.size = size;
            stats.offset = offset;

            if !stats.saved && size > 0 {
                stats.saved = true;
                let _ = std::fs::write(FRAME_PATH, pixels);
                println!(
                    "first frame: {size} bytes, stride {stride}, offset {offset}, \
                     damage meta {has_damage} ({damage_regions} regions), pts {header:?}",
                );
            }
        })
        .register()?;

    let obj = pw::spa::pod::object!(
        pw::spa::utils::SpaTypes::ObjectParamFormat,
        pw::spa::param::ParamType::EnumFormat,
        pw::spa::pod::property!(
            pw::spa::param::format::FormatProperties::MediaType,
            Id,
            pw::spa::param::format::MediaType::Video
        ),
        pw::spa::pod::property!(
            pw::spa::param::format::FormatProperties::MediaSubtype,
            Id,
            pw::spa::param::format::MediaSubtype::Raw
        ),
        pw::spa::pod::property!(
            pw::spa::param::format::FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            // Prefer BGRx: its byte order matches the encoder's BGRA8 input,
            // and it is what KWin usually offers for screen capture.
            pw::spa::param::video::VideoFormat::BGRx,
            pw::spa::param::video::VideoFormat::BGRx,
            pw::spa::param::video::VideoFormat::RGBx,
            pw::spa::param::video::VideoFormat::RGBA,
            pw::spa::param::video::VideoFormat::RGB,
            pw::spa::param::video::VideoFormat::I420,
            pw::spa::param::video::VideoFormat::YUY2,
        ),
        pw::spa::pod::property!(
            pw::spa::param::format::FormatProperties::VideoSize,
            Choice,
            Range,
            Rectangle,
            pw::spa::utils::Rectangle {
                width: 1920,
                height: 1200
            },
            pw::spa::utils::Rectangle {
                width: 1,
                height: 1
            },
            pw::spa::utils::Rectangle {
                width: 4096,
                height: 4096
            }
        ),
        pw::spa::pod::property!(
            pw::spa::param::format::FormatProperties::VideoFramerate,
            Choice,
            Range,
            Fraction,
            pw::spa::utils::Fraction { num: 60, denom: 1 },
            pw::spa::utils::Fraction { num: 0, denom: 1 },
            pw::spa::utils::Fraction {
                num: 1000,
                denom: 1
            }
        ),
    );
    let values: Vec<u8> = pw::spa::pod::serialize::PodSerializer::serialize(
        std::io::Cursor::new(Vec::new()),
        &pw::spa::pod::Value::Object(obj),
    )
    .expect("serialize format pod")
    .0
    .into_inner();
    let mut params = [spa::pod::Pod::from_bytes(&values).expect("parse format pod")];

    stream.connect(
        spa::utils::Direction::Input,
        Some(node_id),
        pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
        &mut params,
    )?;

    println!("connected; sampling for {SAMPLE_SECONDS} s");

    let deadline = Instant::now() + Duration::from_secs(SAMPLE_SECONDS);
    while Instant::now() < deadline {
        mainloop
            .loop_()
            .iterate(pw::loop_::Timeout::Finite(Duration::from_millis(50)));
    }

    let mut stats = stats.borrow_mut();
    let elapsed = stats.started.elapsed().as_secs_f64();
    let cpu = cpu_seconds() - stats.cpu_start;
    stats.interval_us.sort_unstable();
    stats.pts_interval_us.sort_unstable();
    let fps = stats.frames as f64 / elapsed;

    println!("\n--- results ---");
    if let Some(format) = stats.format {
        println!(
            "format: {:?} {}x{} framerate {}/{}",
            format.format(),
            format.size().width,
            format.size().height,
            format.framerate().num,
            format.framerate().denom
        );
    }
    println!(
        "frames: {} in {elapsed:.2} s = {fps:.2} fps; changed {}, unchanged {}",
        stats.frames, stats.changed, stats.unchanged
    );
    println!(
        "damage meta: {} with, {} without",
        stats.damaged, stats.undamaged
    );
    if !stats.interval_us.is_empty() {
        println!(
            "host interval ms: p50 {:.2}, p95 {:.2}, max {:.2}",
            percentile(&stats.interval_us, 50) as f64 / 1000.0,
            percentile(&stats.interval_us, 95) as f64 / 1000.0,
            stats.interval_us.last().copied().unwrap_or(0) as f64 / 1000.0
        );
    }
    if !stats.pts_interval_us.is_empty() {
        let p50 = percentile(
            &stats
                .pts_interval_us
                .iter()
                .map(|v| v.unsigned_abs())
                .collect::<Vec<_>>(),
            50,
        );
        println!("compositor pts interval p50: {:.2} ms", p50 as f64 / 1000.0);
    }
    println!(
        "buffer: {} bytes, stride {}, offset {}",
        stats.size, stats.stride, stats.offset
    );
    println!("cpu: {cpu:.2} s over {elapsed:.2} s = {:.1}% of one core", cpu / elapsed * 100.0);
    println!("first frame written to {FRAME_PATH}");

    Ok(())
}

#[tokio::main]
async fn main() {
    let (stream, fd, restore_token) = match open_portal().await {
        Ok(value) => value,
        Err(error) => {
            eprintln!("portal failed: {error}");
            std::process::exit(1);
        }
    };
    if let Some(token) = restore_token {
        println!("restore token (pass back via LIBRETAB_SC5_TOKEN): {token}");
    }
    println!(
        "stream: node {}, size {:?}, position {:?}, source {:?}",
        stream.pipe_wire_node_id(),
        stream.size(),
        stream.position(),
        stream.source_type()
    );
    if let Err(error) = start_streaming(stream.pipe_wire_node_id(), fd) {
        eprintln!("pipewire failed: {error}");
        std::process::exit(1);
    }
}
