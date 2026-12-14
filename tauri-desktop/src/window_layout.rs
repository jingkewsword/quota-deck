// Geometry is stored independently of Electron and never contains account data.
use serde_json::{json, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let v: Value = serde_json::from_slice(bytes).ok()?;
        if v["version"].as_u64()? != 1 {
            return None;
        }
        let rect = Self {
            x: v["x"].as_i64()?.try_into().ok()?,
            y: v["y"].as_i64()?.try_into().ok()?,
            width: v["width"].as_u64()?.try_into().ok()?,
            height: v["height"].as_u64()?.try_into().ok()?,
        };
        ((1..=32_768).contains(&rect.width) && (1..=32_768).contains(&rect.height)).then_some(rect)
    }

    pub fn encode(self) -> Vec<u8> {
        json!({"version":1,"x":self.x,"y":self.y,"width":self.width,"height":self.height})
            .to_string()
            .into_bytes()
    }

    fn overlap(self, other: Self) -> i64 {
        let axis = |x: i32, w: u32, y: i32, h: u32| {
            ((i64::from(x) + i64::from(w)).min(i64::from(y) + i64::from(h)) - i64::from(x.max(y)))
                .max(0)
        };
        axis(self.x, self.width, other.x, other.width)
            * axis(self.y, self.height, other.y, other.height)
    }

    // Work areas are physical pixels, primary first. The minimum size follows
    // the chosen display's DPI, not an assumed 100% scaling.
    pub fn restore(self, displays: &[(Self, (u32, u32))]) -> Option<Self> {
        let fallback = displays
            .iter()
            .find(|(area, _)| area.width != 0 && area.height != 0)?;
        let &(area, minimum) = displays
            .iter()
            .filter(|(a, _)| self.overlap(*a) > 0)
            .max_by_key(|(a, _)| self.overlap(*a))
            .unwrap_or(fallback);
        let width = self.width.max(minimum.0).min(area.width);
        let height = self.height.max(minimum.1).min(area.height);
        let axis = |pos: i32, start: i32, space: u32, size: u32| {
            let gap = i64::from(space - size);
            let offset = if self.overlap(area) == 0 {
                gap / 2
            } else {
                (i64::from(pos) - i64::from(start)).clamp(0, gap)
            };
            (i64::from(start) + offset).min(i64::from(i32::MAX)) as i32
        };
        Some(Self {
            x: axis(self.x, area.x, area.width, width),
            y: axis(self.y, area.y, area.height, height),
            width,
            height,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rect(x: i32, y: i32, width: u32, height: u32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }
    #[test]
    fn keeps_negative_coordinates_on_a_connected_monitor() {
        let r = rect(-850, 80, 390, 390);
        let displays = [
            (rect(0, 0, 1920, 1040), (290, 170)),
            (rect(-1600, 0, 1600, 900), (435, 255)),
        ];
        assert_eq!(Rect::decode(&r.encode()), Some(r));
        assert_eq!(r.restore(&displays), Some(rect(-850, 80, 435, 390)));
    }
    #[test]
    fn centers_on_the_primary_after_a_monitor_is_unplugged() {
        assert_eq!(
            rect(-850, 80, 390, 390).restore(&[(rect(0, 0, 1920, 1040), (290, 170))]),
            Some(rect(765, 325, 390, 390))
        );
    }
    #[test]
    fn clamps_to_work_area_and_rejects_invalid_prefs() {
        assert_eq!(
            rect(900, 740, 700, 400).restore(&[(rect(0, 0, 1024, 768), (290, 170))]),
            Some(rect(324, 368, 700, 400))
        );
        assert_eq!(
            Rect::decode(b"{\"version\":2,\"x\":0,\"y\":0,\"width\":400,\"height\":400}"),
            None
        );
        assert_eq!(Rect::decode(&rect(i32::MAX, 0, 0, 390).encode()), None);
        assert_eq!(rect(0, 0, 390, 390).restore(&[]), None);
    }
}
