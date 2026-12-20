//! Account-scoped announcement, independent of natural cycle and prediction state.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Announcement {
    pub at: u64,
    pub text: String,
}
impl Announcement {
    /// Explicit offsets keep PST (-08:00) fixed, including during summer.
    pub fn parse(text: &str, now: u64) -> Result<Self, &'static str> {
        let text = text.trim();
        let date = chrono::DateTime::parse_from_rfc3339(text)
            .map_err(|_| "请填写完整日期、时间和 UTC 偏移，例如 2027-01-02T08:00:00-08:00")?;
        let at = u64::try_from(date.timestamp_millis()).map_err(|_| "请选择未来时间")?;
        if at <= now { return Err("请选择未来时间"); }
        Ok(Self { at, text: text.to_owned() })
    }
    pub fn active(&self, now: u64) -> bool {
        self.at > now && Self::parse(&self.text, now).is_ok_and(|entry| entry.at == self.at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_offset_and_expiry() {
        let pst = Announcement::parse("2027-07-20T09:00:00-08:00", 0).unwrap();
        let pdt = Announcement::parse("2027-07-20T09:00:00-07:00", 0).unwrap();
        assert_eq!(pst.at - pdt.at, 3_600_000);
        assert!(pst.active(pst.at - 1));
        assert!(!pst.active(pst.at));
        assert!(Announcement::parse("2027-07-20T09:00:00", 0).is_err());
    }
}
