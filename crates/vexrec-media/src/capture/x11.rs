use std::time::Instant;
use vexrec_core::buffer::{FrameBacking, PixelFormat, PixelImage, VideoFrame};
use vexrec_core::error::Result;
use vexrec_core::geometry::Rect;
use vexrec_display::{DisplayBackend, X11Display};

use super::CaptureTarget;

/// Ultra-fast X11 MIT-SHM + XComposite window + XFixes cursor capture source for recording.
/// Uses a dedicated X11 connection separate from the UI overlay connection.
pub struct X11CaptureSource {
    disp: X11Display,
    target: CaptureTarget,
    width: u32,
    height: u32,
    include_cursor: bool,
    start: Instant,
    last_frame: Option<PixelImage>,
}

impl X11CaptureSource {
    pub fn open(target: CaptureTarget, include_cursor: bool) -> Result<Self> {
        let mut disp = X11Display::connect()?;
        let screen = disp.primary_size();
        let (effective_target, width, height) = match target {
            CaptureTarget::Region(r) => {
                let c = r.clamp_bounds(screen.width, screen.height).snap_even();
                let w = c.width.max(32) & !1;
                let h = c.height.max(32) & !1;
                let adjusted = Rect::new(c.x, c.y, w.min(screen.width), h.min(screen.height));
                (
                    CaptureTarget::Region(adjusted),
                    adjusted.width & !1,
                    adjusted.height & !1,
                )
            }
            CaptureTarget::Fullscreen => (
                CaptureTarget::Fullscreen,
                (screen.width & !1).max(32),
                (screen.height & !1).max(32),
            ),
            CaptureTarget::Window {
                window_id,
                local_crop,
            } => {
                // Probe the live window pixmap to lock even-aligned encoder dimensions
                let probe = disp.capture_window_region(window_id, local_crop, false)?;
                let w = (probe.width & !1).max(32);
                let h = (probe.height & !1).max(32);
                (
                    CaptureTarget::Window {
                        window_id,
                        local_crop,
                    },
                    w,
                    h,
                )
            }
        };
        Ok(Self {
            disp,
            target: effective_target,
            width,
            height,
            include_cursor,
            start: Instant::now(),
            last_frame: None,
        })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn backend_name(&self) -> &'static str {
        match self.target {
            CaptureTarget::Window { .. } => "X11-XComposite-Window",
            _ => "X11-MIT-SHM",
        }
    }

    pub fn capture_frame(&mut self) -> Result<VideoFrame> {
        let raw = match self.target {
            CaptureTarget::Fullscreen => self.disp.capture_screen(None, self.include_cursor),
            CaptureTarget::Region(r) => self.disp.capture_screen(Some(r), self.include_cursor),
            CaptureTarget::Window {
                window_id,
                local_crop,
            } => self
                .disp
                .capture_window_region(window_id, local_crop, self.include_cursor),
        };

        let mut img = match raw {
            Ok(frame) => frame,
            Err(err) => {
                // If a recorded window is temporarily unmapped/minimized, repeat the last valid
                // frame so the encoder & muxer stay strictly monotonic and never corrupt output.
                if let Some(ref prev) = self.last_frame {
                    prev.clone()
                } else {
                    return Err(err);
                }
            }
        };

        if img.width != self.width || img.height != self.height {
            let mut normalized = PixelImage::new(self.width, self.height, PixelFormat::Bgrx8);
            let copy_w = img.width.min(self.width) as usize;
            let copy_h = img.height.min(self.height) as usize;
            let src_stride = img.stride as usize;
            let dst_stride = normalized.stride as usize;
            let s = img.as_bytes();
            let d = normalized.as_mut_bytes();
            for row in 0..copy_h {
                d[row * dst_stride..row * dst_stride + copy_w * 4]
                    .copy_from_slice(&s[row * src_stride..row * src_stride + copy_w * 4]);
            }
            img = normalized;
        }

        if matches!(self.target, CaptureTarget::Window { .. }) {
            self.last_frame = Some(img.clone());
        }

        Ok(VideoFrame {
            width: self.width,
            height: self.height,
            format: img.format,
            pts_ns: self.start.elapsed().as_nanos() as u64,
            damaged: true,
            backing: FrameBacking::Host {
                stride: img.stride,
                data: img.data,
            },
        })
    }
}
