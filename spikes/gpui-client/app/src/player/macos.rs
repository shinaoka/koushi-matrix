//! The player over AVFoundation. Every call into the system is in this file,
//! on the main thread; nothing here logs or formats a path.
//!
//! Only a local file is handed over, and the asset is told to follow no
//! reference to other data. Video frames come out of an
//! `AVPlayerItemVideoOutput` as full-range bi-planar 4:2:0 buffers, the format
//! GPUI's Metal renderer takes. A video that is rotated is rotated by the
//! system (a video composition), so frames arrive upright.

use std::{
    path::Path,
    ptr::NonNull,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use block2::RcBlock;
use objc2::{
    MainThreadMarker,
    rc::Retained,
    runtime::{AnyObject, ProtocolObject},
};
use objc2_av_foundation::{
    AVAssetReferenceRestrictions, AVAsynchronousKeyValueLoading as _, AVMediaTypeAudio,
    AVMediaTypeVideo, AVPlayer, AVPlayerActionAtItemEnd, AVPlayerItem,
    AVPlayerItemDidPlayToEndTimeNotification, AVPlayerItemFailedToPlayToEndTimeNotification,
    AVPlayerItemStatus, AVPlayerItemVideoOutput, AVURLAsset, AVURLAssetReferenceRestrictionsKey,
    AVVideoColorPrimaries_ITU_R_709_2, AVVideoColorPrimariesKey, AVVideoColorPropertiesKey,
    AVVideoComposition, AVVideoTransferFunction_ITU_R_709_2, AVVideoTransferFunctionKey,
    AVVideoYCbCrMatrix_ITU_R_601_4, AVVideoYCbCrMatrixKey,
};
use objc2_core_foundation::CFString;
use objc2_core_media::CMTime;
use objc2_core_video::{
    CVPixelBufferGetHeight, CVPixelBufferGetWidth, kCVPixelBufferIOSurfacePropertiesKey,
    kCVPixelBufferMetalCompatibilityKey, kCVPixelBufferPixelFormatTypeKey,
    kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
};
use objc2_foundation::{
    NSArray, NSDictionary, NSNotification, NSNotificationCenter, NSNumber, NSObjectProtocol,
    NSString, NSURL,
};

use super::{Engine, Frame, Kind, Poll, Status, Wake};

/// What the system's callbacks (on other threads) leave for the main thread.
#[derive(Default)]
struct Shared {
    /// The keys of the asset finished loading, whatever the outcome.
    loaded: AtomicBool,
    ended: AtomicBool,
    failed: AtomicBool,
}

enum Stage {
    Loading(Retained<AVURLAsset>),
    Ready(Loaded),
    Dead(Status),
}

struct Loaded {
    player: Retained<AVPlayer>,
    item: Retained<AVPlayerItem>,
    output: Option<Retained<AVPlayerItemVideoOutput>>,
    observers: Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
}

pub struct Native {
    mtm: MainThreadMarker,
    kind: Kind,
    stage: Stage,
    shared: Arc<Shared>,
    wake: Wake,
    volume: f32,
    muted: bool,
}

/// `AVURLAssetOverrideMIMETypeKey`, looked up instead of linked: it is there
/// from macOS 14, and linking it would keep the client from starting on an
/// older system. Without it a file that has no extension is not played.
fn override_mime_type_key() -> Option<&'static NSString> {
    // SAFETY: the name is a C string; the symbol, where there is one, is the
    // framework's constant `NSString *const`, which is set when the framework
    // is loaded and never changes or goes away. AVFoundation is linked.
    unsafe {
        let symbol = libc::dlsym(
            libc::RTLD_DEFAULT,
            c"AVURLAssetOverrideMIMETypeKey".as_ptr(),
        );
        symbol
            .cast::<Option<&'static NSString>>()
            .as_ref()
            .copied()?
    }
}

/// The first bytes of a file, and its size.
fn read_head(path: &Path) -> std::io::Result<(Vec<u8>, u64)> {
    use std::io::Read as _;
    let file = std::fs::File::open(path)?;
    let size = file.metadata()?.len();
    let mut head = Vec::new();
    file.take(16).read_to_end(&mut head)?;
    Ok((head, size))
}

/// A CoreFoundation string constant as the `NSString` it is bridged to.
fn ns_key(key: &'static CFString) -> &'static NSString {
    // SAFETY: `CFString` is toll-free bridged to `NSString`, so the reference
    // is a valid `NSString` reference.
    unsafe { &*(key as *const CFString as *const NSString) }
}

/// The longest edge of a frame that is drawn. A crafted transform can ask for
/// frames of gigabytes, and one the renderer cannot take costs the window its
/// whole picture.
const MAX_EDGE: f64 = 8192.;

/// Whether the system may be told to turn a video into frames of this size: it
/// throws for an empty one.
fn drawable(width: f64, height: f64) -> bool {
    [width, height]
        .iter()
        .all(|edge| edge.is_finite() && *edge >= 1. && *edge <= MAX_EDGE)
}

/// What frames are asked for: the pixel format GPUI draws, in buffers Metal can
/// read, converted to the one colour matrix its shader knows.
fn output_settings() -> Option<Retained<NSDictionary<NSString, AnyObject>>> {
    let format = NSNumber::new_u32(kCVPixelFormatType_420YpCbCr8BiPlanarFullRange);
    let metal = NSNumber::new_bool(true);
    let surface = NSDictionary::<NSString, AnyObject>::new();
    // SAFETY: reads of the framework's string constants.
    let (properties, colours) = unsafe {
        (
            AVVideoColorPropertiesKey?,
            NSDictionary::<NSString, NSString>::from_slices(
                &[
                    AVVideoColorPrimariesKey?,
                    AVVideoTransferFunctionKey?,
                    AVVideoYCbCrMatrixKey?,
                ],
                &[
                    AVVideoColorPrimaries_ITU_R_709_2?,
                    AVVideoTransferFunction_ITU_R_709_2?,
                    AVVideoYCbCrMatrix_ITU_R_601_4?,
                ],
            ),
        )
    };
    // SAFETY: as above.
    let (format_key, metal_key, surface_key) = unsafe {
        (
            ns_key(kCVPixelBufferPixelFormatTypeKey),
            ns_key(kCVPixelBufferMetalCompatibilityKey),
            ns_key(kCVPixelBufferIOSurfacePropertiesKey),
        )
    };
    Some(NSDictionary::from_slices(
        &[format_key, metal_key, surface_key, properties],
        &[
            &*format as &AnyObject,
            &*metal as &AnyObject,
            &*surface as &AnyObject,
            &*colours as &AnyObject,
        ],
    ))
}

fn seconds(time: CMTime) -> Option<f64> {
    // SAFETY: a plain function over a value.
    let seconds = unsafe { time.seconds() };
    (seconds.is_finite() && seconds >= 0.).then_some(seconds)
}

impl Native {
    /// Starts loading `path`; `None` off the main thread or for a path that is
    /// not an absolute local file.
    pub fn open(path: &Path, kind: Kind, wake: Wake) -> Option<Self> {
        Self::open_on(MainThreadMarker::new()?, path, kind, wake)
    }

    fn open_on(mtm: MainThreadMarker, path: &Path, kind: Kind, wake: Wake) -> Option<Self> {
        if !path.is_absolute() {
            return None;
        }
        let dead = |status| {
            Some(Self {
                mtm,
                kind,
                stage: Stage::Dead(status),
                shared: Arc::default(),
                wake: wake.clone(),
                volume: 1.,
                muted: false,
            })
        };
        // A file that is not there is a failure, not an unplayable format.
        let Ok((head, size)) = read_head(path) else {
            return dead(Status::Failed);
        };
        if size > super::MAX_BYTES {
            return dead(Status::TooLarge);
        }
        let Some(mime) = super::container(&head) else {
            return dead(Status::Unsupported);
        };
        let Some(mime_key) = override_mime_type_key() else {
            return dead(Status::Unsupported);
        };
        let path = NSString::from_str(path.to_str()?);
        let shared = Arc::<Shared>::default();
        // SAFETY: the URL is built from a local path, the options are the system's
        // own keys with values of the types they document, and the keys are
        // strings; the completion block only touches an `Arc` and a `Fn` that
        // may be called from any thread, as the system's documentation requires.
        let asset = unsafe {
            let url = NSURL::fileURLWithPath(&path);
            let restrictions = NSNumber::new_usize(AVAssetReferenceRestrictions::ForbidAll.0);
            let mime = NSString::from_str(mime);
            let options = NSDictionary::from_slices(
                &[AVURLAssetReferenceRestrictionsKey, mime_key],
                &[&*restrictions as &AnyObject, &*mime as &AnyObject],
            );
            let asset = AVURLAsset::URLAssetWithURL_options(&url, Some(&options));
            let keys = NSArray::from_retained_slice(&[
                NSString::from_str("playable"),
                NSString::from_str("tracks"),
                NSString::from_str("duration"),
            ]);
            let (flag, news) = (shared.clone(), wake.clone());
            let done = RcBlock::new(move || {
                flag.loaded.store(true, Ordering::SeqCst);
                news();
            });
            asset.loadValuesAsynchronouslyForKeys_completionHandler(&keys, Some(&done));
            asset
        };
        Some(Self {
            mtm,
            kind,
            stage: Stage::Loading(asset),
            shared,
            wake,
            volume: 1.,
            muted: false,
        })
    }

    /// Builds the player once the asset says what it holds. The track and
    /// composition loaders that replace the deprecated calls need a run loop of
    /// their own; the keys are loaded before they are read here.
    #[allow(deprecated)]
    fn finish_loading(&mut self, asset: Retained<AVURLAsset>) {
        // SAFETY: reads of an asset whose keys finished loading, on the main
        // thread; the arrays and strings are the system's own.
        let (playable, has_audio, video_track) = unsafe {
            let audio = AVMediaTypeAudio.map(|kind| asset.tracksWithMediaType(kind));
            let video = AVMediaTypeVideo.map(|kind| asset.tracksWithMediaType(kind));
            (
                asset.isPlayable(),
                audio.is_some_and(|tracks| tracks.count() > 0),
                video.and_then(|tracks| tracks.firstObject()),
            )
        };
        if !playable || (!has_audio && video_track.is_none()) {
            self.stage = Stage::Dead(Status::Unsupported);
            return;
        }
        let mtm = self.mtm;
        // SAFETY: main-thread construction of the system's player objects over a
        // playable asset; the dictionary holds a number and a boolean under the
        // system's own keys, and the pixel format is the one GPUI draws.
        let loaded = unsafe {
            let item = AVPlayerItem::playerItemWithAsset(&asset, mtm);
            let mut output = None;
            if self.kind == Kind::Video
                && let Some(track) = &video_track
            {
                let Some(settings) = output_settings() else {
                    self.stage = Stage::Dead(Status::Unsupported);
                    return;
                };
                let out =
                    AVPlayerItemVideoOutput::initWithOutputSettings(mtm.alloc(), Some(&settings));
                item.addOutput(&out);
                // A turned video is turned by the system, so that frames come
                // out upright.
                let turn = track.preferredTransform();
                if turn.a != 1. || turn.b != 0. || turn.c != 0. || turn.d != 1. {
                    let composition =
                        AVVideoComposition::videoCompositionWithPropertiesOfAsset(&asset);
                    // Setting one that is empty raises an exception, which
                    // would end the client.
                    let size = composition.renderSize();
                    if !drawable(size.width, size.height)
                        || seconds(composition.frameDuration()).is_none_or(|time| time <= 0.)
                    {
                        self.stage = Stage::Dead(Status::Unsupported);
                        return;
                    }
                    item.setVideoComposition(Some(&composition));
                }
                output = Some(out);
            }
            let player = AVPlayer::playerWithPlayerItem(Some(&item), mtm);
            player.setActionAtItemEnd(AVPlayerActionAtItemEnd::Pause);
            player.setVolume(self.volume);
            player.setMuted(self.muted);
            let center = NSNotificationCenter::defaultCenter();
            let object: &AnyObject = &item;
            let ended = {
                let (shared, wake) = (self.shared.clone(), self.wake.clone());
                RcBlock::new(move |_: NonNull<NSNotification>| {
                    shared.ended.store(true, Ordering::SeqCst);
                    wake();
                })
            };
            let failed = {
                let (shared, wake) = (self.shared.clone(), self.wake.clone());
                RcBlock::new(move |_: NonNull<NSNotification>| {
                    shared.failed.store(true, Ordering::SeqCst);
                    wake();
                })
            };
            let observers = vec![
                center.addObserverForName_object_queue_usingBlock(
                    Some(AVPlayerItemDidPlayToEndTimeNotification),
                    Some(object),
                    None,
                    &ended,
                ),
                center.addObserverForName_object_queue_usingBlock(
                    Some(AVPlayerItemFailedToPlayToEndTimeNotification),
                    Some(object),
                    None,
                    &failed,
                ),
            ];
            Loaded {
                player,
                item,
                output,
                observers,
            }
        };
        self.stage = Stage::Ready(loaded);
    }
}

impl Engine for Native {
    fn play(&mut self) {
        if let Stage::Ready(loaded) = &self.stage {
            self.shared.ended.store(false, Ordering::SeqCst);
            // SAFETY: a call on the player this value owns, on the main thread.
            unsafe { loaded.player.play() };
        }
    }

    fn pause(&mut self) {
        if let Stage::Ready(loaded) = &self.stage {
            // SAFETY: as in `play`.
            unsafe { loaded.player.pause() };
        }
    }

    fn seek(&mut self, to: Duration) {
        if let Stage::Ready(loaded) = &self.stage {
            self.shared.ended.store(false, Ordering::SeqCst);
            // SAFETY: as in `play`; the time is a valid one.
            unsafe {
                // Exactly there: by default the system may stop at a key
                // frame far away.
                let exact = CMTime::with_seconds(0., 600);
                loaded.player.seekToTime_toleranceBefore_toleranceAfter(
                    CMTime::with_seconds(to.as_secs_f64(), 600),
                    exact,
                    exact,
                );
            }
        }
    }

    fn set_volume(&mut self, volume: f32) {
        self.volume = volume;
        if let Stage::Ready(loaded) = &self.stage {
            // SAFETY: as in `play`.
            unsafe { loaded.player.setVolume(volume) };
        }
    }

    fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
        if let Stage::Ready(loaded) = &self.stage {
            // SAFETY: as in `play`.
            unsafe { loaded.player.setMuted(muted) };
        }
    }

    fn poll(&mut self) -> Poll {
        if let Stage::Loading(asset) = &self.stage
            && self.shared.loaded.load(Ordering::SeqCst)
        {
            let asset = asset.clone();
            self.finish_loading(asset);
        }
        match &self.stage {
            Stage::Loading(_) => Poll::LOADING,
            Stage::Dead(status) => Poll {
                status: *status,
                ..Poll::LOADING
            },
            Stage::Ready(loaded) => {
                // SAFETY: reads from the player this value owns, on the main
                // thread.
                let (failed, position, duration) = unsafe {
                    (
                        loaded.item.status() == AVPlayerItemStatus::Failed,
                        seconds(loaded.player.currentTime()),
                        seconds(loaded.item.duration()),
                    )
                };
                let status = if failed || self.shared.failed.load(Ordering::SeqCst) {
                    Status::Unsupported
                } else {
                    Status::Ready
                };
                let duration = duration.map(Duration::from_secs_f64);
                let ended = self.shared.ended.load(Ordering::SeqCst);
                let position = match (ended, duration) {
                    (true, Some(total)) => total,
                    _ => position.map_or(Duration::ZERO, Duration::from_secs_f64),
                };
                Poll {
                    status,
                    position,
                    duration,
                    ended,
                }
            }
        }
    }

    fn frame(&mut self) -> Option<Frame> {
        let Stage::Ready(loaded) = &self.stage else {
            return None;
        };
        let output = loaded.output.as_ref()?;
        // SAFETY: calls on the output this value owns, on the main thread; the
        // buffer comes back retained once, and the null pointer says that the
        // display time is not wanted.
        let buffer = unsafe {
            let time = loaded.item.currentTime();
            if !output.hasNewPixelBufferForItemTime(time) {
                return None;
            }
            output.copyPixelBufferForItemTime_itemTimeForDisplay(time, std::ptr::null_mut())?
        };
        if !drawable(
            CVPixelBufferGetWidth(&buffer) as f64,
            CVPixelBufferGetHeight(&buffer) as f64,
        ) {
            self.shared.failed.store(true, Ordering::SeqCst);
            return None;
        }
        Some(Frame {
            source: SurfaceSource::Surface(buffer.into()),
        })
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        if let Stage::Ready(loaded) = &self.stage {
            let center = NSNotificationCenter::defaultCenter();
            // SAFETY: the observers are the tokens this value was given, removed
            // once; the player is stopped and emptied so that nothing keeps
            // decoding after it is released.
            unsafe {
                for observer in &loaded.observers {
                    center.removeObserver(observer.as_ref());
                }
                loaded.player.pause();
                if let Some(output) = &loaded.output {
                    loaded.item.removeOutput(output);
                }
                loaded.player.replaceCurrentItemWithPlayerItem(None);
            }
        }
    }
}

use gpui_kit::SurfaceSource;

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use std::time::Instant;

    /// Half a second of silence: 8 kHz, mono, 16 bits.
    fn silence() -> Vec<u8> {
        let samples = 4000u32;
        let data = samples * 2;
        let mut wav = Vec::new();
        wav.extend(b"RIFF");
        wav.extend((36 + data).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        wav.extend(1u16.to_le_bytes());
        wav.extend(1u16.to_le_bytes());
        wav.extend(8000u32.to_le_bytes());
        wav.extend(16000u32.to_le_bytes());
        wav.extend(2u16.to_le_bytes());
        wav.extend(16u16.to_le_bytes());
        wav.extend(b"data");
        wav.extend(data.to_le_bytes());
        wav.extend(std::iter::repeat_n(0u8, data as usize));
        wav
    }

    fn open_file(name: &str, bytes: &[u8]) -> (std::path::PathBuf, Option<Native>) {
        let dir =
            std::env::temp_dir().join(format!("koushi-gpui-player-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // As Core keeps it: without an extension.
        let path = dir.join("sound");
        std::fs::write(&path, bytes).unwrap();
        // SAFETY: this test runs without a window and draws nothing; the system
        // player is used from this one thread only.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let native = Native::open_on(mtm, &path, Kind::Audio, Arc::new(|| {}));
        (dir, native)
    }

    fn settled(native: &mut Native) -> Poll {
        let start = Instant::now();
        loop {
            let poll = native.poll();
            if poll.status != Status::Loading || start.elapsed() > Duration::from_secs(10) {
                return poll;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_generated_sound_loads_seeks_and_is_released() {
        let (dir, native) = open_file("ok", &silence());
        let mut native = native.unwrap();
        let poll = settled(&mut native);
        assert_eq!(poll.status, Status::Ready);
        let total = poll.duration.unwrap().as_secs_f64();
        assert!((total - 0.5).abs() < 0.05, "{total}");
        // Muted, and paused: nothing is heard, and a seek lands where asked.
        native.set_muted(true);
        native.set_volume(0.5);
        native.seek(Duration::from_millis(250));
        let position = native.poll().position.as_secs_f64();
        assert!((position - 0.25).abs() < 0.1, "{position}");
        assert!(native.frame().is_none(), "audio has no frames");
        drop(native);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn bytes_the_system_cannot_decode_are_unsupported() {
        let (dir, native) = open_file("junk", b"not a sound at all");
        let mut native = native.unwrap();
        assert_eq!(settled(&mut native).status, Status::Unsupported);
        drop(native);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn frames_that_are_empty_or_enormous_are_refused() {
        assert!(drawable(1920., 1080.));
        assert!(drawable(MAX_EDGE, 1.));
        assert!(!drawable(0., 1080.));
        assert!(!drawable(25800., 40000.));
        assert!(!drawable(f64::NAN, 10.));
        assert!(!drawable(f64::INFINITY, 10.));
    }

    #[test]
    fn the_system_takes_the_settings_of_the_video_output() {
        let settings = output_settings().expect("the constants are there");
        // It raises an exception for settings it does not take.
        // SAFETY: as in `open_file`.
        unsafe {
            let mtm = MainThreadMarker::new_unchecked();
            AVPlayerItemVideoOutput::initWithOutputSettings(mtm.alloc(), Some(&settings));
        }
    }

    #[test]
    fn a_missing_file_fails_and_only_local_files_open() {
        let (dir, native) = open_file("missing", &silence());
        drop(native);
        std::fs::remove_dir_all(&dir).unwrap();
        // SAFETY: as above.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let wake: Wake = Arc::new(|| {});
        let mut gone = Native::open_on(mtm, &dir.join("sound"), Kind::Audio, wake.clone()).unwrap();
        assert_eq!(settled(&mut gone).status, Status::Failed);
        assert!(Native::open_on(mtm, Path::new("relative.wav"), Kind::Audio, wake).is_none());
    }
}
