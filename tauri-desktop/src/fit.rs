//! The webview measures content in CSS pixels. Keep native geometry in
//! physical pixels so fitting never rounds the user's width at fractional DPI.
fn fitted_height(desired: u32, scale: f64, work_height: u32) -> u32 {
    let minimum = (140. * scale).ceil() as u32;
    desired
        .max(minimum)
        .min(work_height)
}

fn fitted_top(y: i32, height: u32, work_y: i32, work_height: u32) -> i32 {
    let last_top = work_y.saturating_add(work_height.saturating_sub(height) as i32);
    y.clamp(work_y, last_top)
}

#[cfg(feature = "desktop")]
#[tauri::command]
pub(crate) async fn fit_widget_height(
    window: tauri::WebviewWindow,
    height: u32,
    viewport_width: u32,
    viewport_height: u32,
) -> tauri::Result<bool> {
    if window.label() != "main"
        || crate::dock::busy(&window)
        || window.is_minimized()?
        || window.is_maximized()?
        || window.is_fullscreen()?
    {
        return Ok(true);
    }
    let Some(monitor) = window.current_monitor()? else {
        return Ok(true);
    };
    let work = monitor.work_area();
    let scale = window.scale_factor()?;
    let target = fitted_height(height, scale, work.size.height);
    let position = window.outer_position()?;
    let size = window.inner_size()?;
    // A drag or DPI change can overtake the request. Allow only CSS viewport
    // rounding between measuring the DOM and receiving the command.
    let tolerance = scale.ceil() as u32;
    if size.width.abs_diff(viewport_width) > tolerance
        || size.height.abs_diff(viewport_height) > tolerance
    {
        return Ok(false);
    }
    if target == 0 || size.height == target {
        return Ok(true);
    }
    window.set_size(tauri::PhysicalSize::new(size.width, target))?;
    if target > size.height {
        let y = fitted_top(position.y, target, work.position.y, work.size.height);
        if y != position.y {
            window.set_position(tauri::PhysicalPosition::new(position.x, y))?;
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn respects_fractional_dpi_and_monitor_limit() {
        assert_eq!(fitted_height(92, 1.25, 1080), 175);
        assert_eq!(fitted_height(621, 1.5, 1080), 621);
        assert_eq!(fitted_height(1700, 1.5, 821), 821);
    }

    #[test]
    fn growing_near_the_bottom_stays_on_the_same_monitor() {
        assert_eq!(fitted_top(-540, 400, -1080, 1040), -540);
        assert_eq!(fitted_top(-240, 400, -1080, 1040), -440);
        assert_eq!(fitted_top(900, 420, 40, 1000), 620);
    }
}
