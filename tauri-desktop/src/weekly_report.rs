//! Read-only daily totals. Raw observations never cross the report IPC boundary.
use chrono::{DateTime, Datelike, Local};
use quota_app::{Dataset, Options};
use quota_deck_forecast::{Mode, WeightedOptions};
use quota_model::calendar::day_segments_with;
use serde_json::{json, Value};

fn local(time: u64) -> Option<DateTime<Local>> {
    Some(DateTime::from_timestamp_millis(time.try_into().ok()?)?.with_timezone(&Local))
}

fn sections(
    dataset: &Dataset,
    now: u64,
    interval_minutes: u64,
    weighted: WeightedOptions,
) -> Vec<Value> {
    let options = Options {
        mode: Mode::Off,
        previous: true,
        interval_minutes,
        weighted,
        ..Default::default()
    };
    dataset
        .analyze(now, options)
        .into_iter()
        .filter_map(|a| {
            let facts = &a.facts;
            let span = facts.span;
            let calendar = day_segments_with(span.end, span.duration(), span.start, |t| {
                let d = local(t)?;
                Some((d.year().try_into().ok()?, d.month() as u16, d.day() as u16))
            })?;
            let days: Vec<_> = calendar
                .into_iter()
                .map(|day| {
                    let sample = facts.daily.iter().find(|d| d.start_ms == day.start_ms);
                    json!({
                        "date": day.label,
                        "used": sample.map(|d| d.used),
                        "rate": sample.map(|d| d.rate)
                    })
                })
                .collect();
            let title = match facts.meter.period_ms {
                Some(ms) if ms % 3_600_000 == 0 => {
                    format!("{} · {} 小时窗口", facts.meter.label, ms / 3_600_000)
                }
                _ => facts.meter.label.clone(),
            };
            let range = format!(
                "{} 至 {}",
                local(span.start)?.format("%Y-%m-%d %H:%M"),
                local(span.end)?.format("%Y-%m-%d %H:%M")
            );
            Some(json!({"title":title,"range":range,"days":days}))
        })
        .collect()
}

#[cfg(feature = "desktop")]
use tauri::{Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

#[cfg(feature = "desktop")]
#[tauri::command]
pub async fn open_weekly_report(
    window: WebviewWindow,
    interval_minutes: u64,
    weighted: WeightedOptions,
    light: bool,
) -> Result<(), &'static str> {
    if window.label() != "main" {
        return Err("请从主窗口打开周报");
    }
    let prefs =
        json!({"light":light,"intervalMinutes":interval_minutes.clamp(1,60),"weighted":weighted});
    let pinned = window.is_always_on_top().unwrap_or(false);
    if let Some(report) = window.get_webview_window("report") {
        let _ = report.set_always_on_top(pinned);
        let _ = report.unminimize();
        report
            .eval(format!("window.loadReport({prefs})"))
            .map_err(|_| "无法更新周报")?;
        return report.set_focus().map_err(|_| "无法显示周报");
    }
    WebviewWindowBuilder::new(
        window.app_handle(),
        "report",
        WebviewUrl::App("report.html".into()),
    )
    .initialization_script(format!("window.reportPreferences={prefs};"))
    .title("Quota Deck · 上周用量周报")
    .inner_size(570., 680.)
    .min_inner_size(410., 300.)
    .always_on_top(pinned)
    .center()
    .build()
    .map_err(|_| "无法打开周报")?;
    Ok(())
}

#[cfg(feature = "desktop")]
#[tauri::command]
pub async fn weekly_report_data(
    window: WebviewWindow,
    state: tauri::State<'_, crate::desktop::AppState>,
    interval_minutes: u64,
    weighted: WeightedOptions,
) -> Result<Vec<Value>, &'static str> {
    use std::sync::Arc;
    if window.label() != "report" {
        return Err("请从周报窗口查看");
    }
    let snapshot = state
        .snapshot
        .lock()
        .map_err(|_| "周报不可用")?
        .clone()
        .ok_or("暂无额度快照，请在主窗口刷新后重新打开周报。")?;
    let expected = Arc::downgrade(&snapshot);
    let data = tauri::async_runtime::spawn_blocking(move || {
        sections(
            &snapshot,
            quota_deck_rust::providers::clock(),
            interval_minutes,
            weighted,
        )
    })
    .await
    .map_err(|_| "无法计算周报")?;
    if !state
        .snapshot
        .lock()
        .map_err(|_| "周报不可用")?
        .as_ref()
        .is_some_and(|s| expected.ptr_eq(&Arc::downgrade(s)))
    {
        return Err("额度数据已更新，请重新打开周报。");
    }
    Ok(data)
}

#[cfg(any(test, all(feature = "desktop", any(windows, target_os = "macos"))))]
fn write_png(path: &std::path::Path, bytes: &[u8]) -> Result<(), &'static str> {
    use std::{
        fs::File,
        io::{ErrorKind, Write},
    };
    if !path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
    {
        return Err("请使用 .png 扩展名");
    }
    let mut file = File::create_new(path).map_err(|e| match e.kind() {
        ErrorKind::AlreadyExists => "文件已存在，请换一个文件名",
        _ => "无法创建 PNG 文件",
    })?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|_| "PNG 写入失败，文件可能不完整")
}

#[cfg(all(feature = "desktop", windows))]
fn save_dialog(window: WebviewWindow, bytes: &[u8]) -> Result<bool, &'static str> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};
    use windows_sys::{core::w, Win32::UI::Controls::Dialogs::*};
    let mut name = vec![0u16; 32768];
    for (out, c) in name.iter_mut().zip("Codex-上周用量.png".encode_utf16()) {
        *out = c;
    }
    // Keep the filename buffer alive and writable until the modal dialog returns.
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: window.hwnd().map_err(|_| "周报窗口已关闭")?.0,
        lpstrFilter: w!("PNG 图片\0*.png\0"),
        nFilterIndex: 1,
        lpstrDefExt: w!("png"),
        lpstrFile: name.as_mut_ptr(),
        nMaxFile: name.len() as u32,
        Flags: OFN_EXPLORER | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    if unsafe { GetSaveFileNameW(&mut dialog) } == 0 {
        return if unsafe { CommDlgExtendedError() } == 0 {
            Ok(false)
        } else {
            Err("无法打开保存对话框")
        };
    }
    let end = name.iter().position(|c| *c == 0).ok_or("文件名过长")?;
    write_png(&PathBuf::from(OsString::from_wide(&name[..end])), bytes)?;
    Ok(true)
}

#[cfg(feature = "desktop")]
#[tauri::command]
pub async fn save_weekly_png(
    window: WebviewWindow,
    request: tauri::ipc::Request<'_>,
) -> Result<bool, &'static str> {
    if window.label() != "report" {
        return Err("请从周报窗口保存");
    }
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else {
        return Err("没有收到 PNG 图片");
    };
    if bytes.len() > 16 * 1024 * 1024
        || !bytes.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")
        || !bytes.ends_with(b"\0\0\0\0IEND\xaeB`\x82")
    {
        return Err("PNG 图片无效或过大");
    }
    #[cfg(windows)]
    {
        let bytes = bytes.clone();
        tauri::async_runtime::spawn_blocking(move || save_dialog(window, &bytes))
            .await
            .map_err(|_| "无法保存 PNG")?
    }
    #[cfg(target_os = "macos")]
    {
        use tauri::Manager;
        let dir = window
            .app_handle()
            .path()
            .download_dir()
            .map_err(|_| "找不到下载目录")?;
        let bytes = bytes.clone();
        tauri::async_runtime::spawn_blocking(move || {
            // Only an explicit export from this report can create a new file.
            // The renderer cannot supply a path or overwrite another export.
            let path = dir.join(format!(
                "Codex-上周用量-{}.png",
                quota_deck_rust::providers::clock()
            ));
            write_png(&path, &bytes)?;
            let _ = std::process::Command::new("/usr/bin/open")
                .arg("-R")
                .arg(path)
                .status();
            Ok(true)
        })
        .await
        .map_err(|_| "无法保存 PNG")?
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    Err("此平台暂不支持保存 PNG")
}

#[cfg(test)]
mod tests {
    use super::*;
    use quota_model::history::WEEK;

    #[test]
    fn weekly_report_keeps_gaps_separate_from_usage() {
        let end = 1_800_000_000_000u64;
        let window = |reset: u64, used: u32| {
            json!({"windows":[{"id":"weekly","label":"合成额度","periodMs":WEEK,
                "resetAt":reset,"usedPercent":used}]})
        };
        let at = end - 3_600_000;
        let data = Dataset::codex(&json!({
            "providers":{"codex":{"data":window(end+WEEK,3)}},
            "history":[
                {"provider":"codex","timestampMs":at,"data":window(end,10)},
                {"provider":"codex","timestampMs":at+300_000,"data":window(end,16)},
                {"provider":"codex","timestampMs":end+1,"data":window(end+WEEK,3)}
            ]
        }));
        let report = sections(&data, end + 1, 5, Default::default());
        let days = report[0]["days"].as_array().unwrap();
        assert!(days
            .iter()
            .any(|d| d["used"].is_null() && d["rate"].is_null()));
        assert_eq!(
            days.iter().filter_map(|d| d["used"].as_f64()).sum::<f64>(),
            6.
        );
        assert!(days.iter().any(|d| d["rate"] == 72.));
    }

    #[test]
    fn weekly_report_refuses_to_overwrite() {
        let path = std::env::temp_dir().join(format!(
            "report-{}-{}.png",
            std::process::id(),
            Local::now().timestamp_micros()
        ));
        write_png(&path, b"keep").unwrap();
        assert!(write_png(&path, b"replace").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"keep");
        std::fs::remove_file(path).unwrap();
    }
}
