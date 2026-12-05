use vexrec_core::buffer::{PixelFormat, PixelImage};
use vexrec_core::geometry::Point;

const EDGE_THRESH: u16 = 22;

/// Fast pure-Rust Sobel + 1px NMS edge & corner map for Shift-snap region selection/resizing.
#[derive(Debug, Clone)]
pub struct EdgeMap {
    pub width: u32,
    pub height: u32,
    h_edge: Vec<u8>,
    v_edge: Vec<u8>,
    corner: Vec<u8>,
}

impl EdgeMap {
    pub fn from_image(img: &PixelImage) -> Self {
        let w = img.width as usize;
        let h = img.height as usize;
        if w < 3 || h < 3 {
            return Self {
                width: img.width,
                height: img.height,
                h_edge: vec![0; w * h],
                v_edge: vec![0; w * h],
                corner: vec![0; w * h],
            };
        }

        let mut luma = vec![0u8; w * h];
        let bytes = img.as_bytes();
        let stride = img.stride as usize;
        let is_rgba = matches!(img.format, PixelFormat::Rgba8);

        for y in 0..h {
            let row = &bytes[y * stride..];
            let dst = &mut luma[y * w..(y + 1) * w];
            for x in 0..w {
                let o = x * 4;
                let (r, g, b) = if is_rgba {
                    (row[o] as u32, row[o + 1] as u32, row[o + 2] as u32)
                } else {
                    (row[o + 2] as u32, row[o + 1] as u32, row[o] as u32)
                };
                dst[x] = ((r * 77 + g * 150 + b * 29) >> 8) as u8;
            }
        }

        let mut gx = vec![0u16; w * h];
        let mut gy = vec![0u16; w * h];

        for y in 1..h - 1 {
            let r0 = &luma[(y - 1) * w..y * w];
            let r1 = &luma[y * w..(y + 1) * w];
            let r2 = &luma[(y + 1) * w..(y + 2) * w];
            let gx_row = &mut gx[y * w..(y + 1) * w];
            let gy_row = &mut gy[y * w..(y + 1) * w];

            for x in 1..w - 1 {
                let tl = r0[x - 1] as i32;
                let t = r0[x] as i32;
                let tr = r0[x + 1] as i32;
                let l = r1[x - 1] as i32;
                let r = r1[x + 1] as i32;
                let bl = r2[x - 1] as i32;
                let b = r2[x] as i32;
                let br = r2[x + 1] as i32;

                let dx = (-tl + tr - 2 * l + 2 * r - bl + br).abs() >> 2;
                let dy = (-tl - 2 * t - tr + bl + 2 * b + br).abs() >> 2;
                gx_row[x] = dx as u16;
                gy_row[x] = dy as u16;
            }
        }

        let mut v_edge = vec![0u8; w * h];
        let mut h_edge = vec![0u8; w * h];
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let idx = y * w + x;
                let vx = gx[idx];
                let hy = gy[idx];
                if vx >= EDGE_THRESH
                    && vx >= gx[idx - 1]
                    && vx > gx[idx + 1]
                    && vx.saturating_mul(2) >= hy
                {
                    v_edge[idx] = 1;
                }
                if hy >= EDGE_THRESH
                    && hy >= gy[idx - w]
                    && hy > gy[idx + w]
                    && hy.saturating_mul(2) >= vx
                {
                    h_edge[idx] = 1;
                }
            }
        }

        let mut corner = vec![0u8; w * h];
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let idx = y * w + x;
                if v_edge[idx] == 0 && h_edge[idx] == 0 {
                    continue;
                }
                let mut has_v = false;
                let mut has_h = false;
                for dy in -1i32..=1 {
                    let row = (y as i32 + dy) as usize * w;
                    for dx in -1i32..=1 {
                        let k = row + (x as i32 + dx) as usize;
                        has_v |= v_edge[k] != 0;
                        has_h |= h_edge[k] != 0;
                    }
                }
                if has_v && has_h {
                    corner[idx] = 1;
                }
            }
        }

        Self {
            width: img.width,
            height: img.height,
            h_edge,
            v_edge,
            corner,
        }
    }

    /// Snaps `(px, py)` to the nearest detected corner within `radius`, falling back to the nearest edge pixel.
    pub fn snap_point(&self, px: i32, py: i32, radius: i32) -> Option<Point> {
        let w = self.width as i32;
        let h = self.height as i32;
        if w <= 0 || h <= 0 {
            return None;
        }
        let x0 = (px - radius).max(0);
        let x1 = (px + radius).min(w - 1);
        let y0 = (py - radius).max(0);
        let y1 = (py + radius).min(h - 1);
        let max_d2 = radius * radius;

        let mut best_corner: Option<(i32, Point)> = None;
        let mut best_edge: Option<(i32, Point)> = None;

        for y in y0..=y1 {
            let row = (y as usize) * (w as usize);
            let dy = y - py;
            for x in x0..=x1 {
                let dx = x - px;
                let d2 = dx * dx + dy * dy;
                if d2 > max_d2 {
                    continue;
                }
                let idx = row + x as usize;
                if self.corner[idx] != 0 {
                    if best_corner.map(|(bd, _)| d2 < bd).unwrap_or(true) {
                        best_corner = Some((d2, Point::new(x, y)));
                    }
                } else if self.v_edge[idx] != 0 || self.h_edge[idx] != 0 {
                    if best_edge.map(|(bd, _)| d2 < bd).unwrap_or(true) {
                        best_edge = Some((d2, Point::new(x, y)));
                    }
                }
            }
        }

        best_corner.or(best_edge).map(|(_, pt)| pt)
    }

    /// Snaps a horizontal resize edge (`Top` / `Bottom`) to the nearest horizontal edge line within `radius_y`.
    pub fn snap_horizontal_edge(&self, px: i32, py: i32, radius_y: i32) -> Option<i32> {
        let w = self.width as i32;
        let h = self.height as i32;
        if w <= 0 || h <= 0 {
            return None;
        }
        let x0 = (px - 18).max(0);
        let x1 = (px + 18).min(w - 1);
        let y0 = (py - radius_y).max(0);
        let y1 = (py + radius_y).min(h - 1);

        let mut best: Option<(i32, i32, i32)> = None; // (dist_y, -support, y)
        for y in y0..=y1 {
            let row = (y as usize) * (w as usize);
            let mut support = 0i32;
            for x in x0..=x1 {
                if self.h_edge[row + x as usize] != 0 {
                    support += 1;
                }
            }
            if support > 0 {
                let dist = (y - py).abs();
                let cand = (dist, -support, y);
                if best.map(|b| cand < b).unwrap_or(true) {
                    best = Some(cand);
                }
            }
        }
        best.map(|(_, _, y)| y)
    }

    /// Snaps a vertical resize edge (`Left` / `Right`) to the nearest vertical edge line within `radius_x`.
    pub fn snap_vertical_edge(&self, px: i32, py: i32, radius_x: i32) -> Option<i32> {
        let w = self.width as i32;
        let h = self.height as i32;
        if w <= 0 || h <= 0 {
            return None;
        }
        let x0 = (px - radius_x).max(0);
        let x1 = (px + radius_x).min(w - 1);
        let y0 = (py - 18).max(0);
        let y1 = (py + 18).min(h - 1);

        let mut best: Option<(i32, i32, i32)> = None; // (dist_x, -support, x)
        for x in x0..=x1 {
            let mut support = 0i32;
            for y in y0..=y1 {
                if self.v_edge[(y as usize) * (w as usize) + x as usize] != 0 {
                    support += 1;
                }
            }
            if support > 0 {
                let dist = (x - px).abs();
                let cand = (dist, -support, x);
                if best.map(|b| cand < b).unwrap_or(true) {
                    best = Some(cand);
                }
            }
        }
        best.map(|(_, _, x)| x)
    }
}

/// Samples `[R, G, B]` at `(px, py)` from `img`.
pub fn sample_pixel_rgb(img: &PixelImage, px: i32, py: i32) -> Option<[u8; 3]> {
    if px < 0 || py < 0 || px >= img.width as i32 || py >= img.height as i32 {
        return None;
    }
    let off = (py as usize) * (img.stride as usize) + (px as usize) * 4;
    let bytes = img.as_bytes();
    if off + 3 >= bytes.len() {
        return None;
    }
    if matches!(img.format, PixelFormat::Rgba8) {
        Some([bytes[off], bytes[off + 1], bytes[off + 2]])
    } else {
        Some([bytes[off + 2], bytes[off + 1], bytes[off]])
    }
}

#[cfg(test)]
mod tests {
    use super::{sample_pixel_rgb, EdgeMap};
    use vexrec_core::buffer::{PixelFormat, PixelImage};

    #[test]
    fn test_edge_map_detects_box_corners_and_sides() {
        let mut img = PixelImage::new(120, 120, PixelFormat::Bgrx8);
        let stride = img.stride as usize;
        let data = img.as_mut_bytes();
        // Dark background (20, 20, 20), bright UI box at [30..80, 40..90]
        for y in 0..120usize {
            for x in 0..120usize {
                let off = y * stride + x * 4;
                let v = if (30..80).contains(&x) && (40..90).contains(&y) {
                    235
                } else {
                    20
                };
                data[off] = v;
                data[off + 1] = v;
                data[off + 2] = v;
                data[off + 3] = 255;
            }
        }

        let map = EdgeMap::from_image(&img);
        let corner = map.snap_point(35, 44, 15).expect("expected corner snap");
        assert!((corner.x - 30).abs() <= 1 && (corner.y - 40).abs() <= 1);

        let h_y = map.snap_horizontal_edge(55, 45, 12).expect("expected horizontal edge");
        assert!((h_y - 40).abs() <= 1);

        let v_x = map.snap_vertical_edge(75, 65, 12).expect("expected vertical edge");
        assert!((v_x - 80).abs() <= 1);

        assert_eq!(sample_pixel_rgb(&img, 50, 50), Some([235, 235, 235]));
    }
}
