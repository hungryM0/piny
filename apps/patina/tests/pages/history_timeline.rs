use super::*;

pub(super) fn open_icon_details(hwnd: HWND, name: &str) -> Result<(), Error> {
    let icon = wait("detail icon", || {
        button(hwnd, &format!("View details for {name}"))
    })?;
    let rect = unsafe { icon.CurrentBoundingRectangle()? };
    assert!(rect.right - rect.left <= 40 && rect.bottom - rect.top <= 40);
    activate_control(hwnd, &icon, false)?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(600);
    while std::time::Instant::now() < deadline {
        assert!(
            button(hwnd, "Close").is_none(),
            "single icon click opened details"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let label = wait("distribution name", || named(hwnd, name))?;
    activate_control(hwnd, &label, false)?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(600);
    while std::time::Instant::now() < deadline {
        assert!(button(hwnd, "Close").is_none(), "row name opened details");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let at = client_center(hwnd, &icon)?;
    unsafe {
        PostMessageW(Some(hwnd), WM_MOUSEMOVE, WPARAM(0), at)?;
        for _ in 0..2 {
            PostMessageW(Some(hwnd), WM_LBUTTONDOWN, WPARAM(1), at)?;
            PostMessageW(Some(hwnd), WM_LBUTTONUP, WPARAM(0), at)?;
        }
    }
    wait("double icon click opens details", || button(hwnd, "Close"))?;
    Ok(())
}

fn records_panel(hwnd: HWND) -> Option<IUIAutomationElement> {
    controls(hwnd).ok()?.into_iter().find(|el| unsafe {
        el.CurrentAutomationId()
            .is_ok_and(|id| id == "timeline-records-dialog")
    })
}

pub(super) fn check_records(hwnd: HWND) -> Result<(), Error> {
    wait("card timeline dialog", || records_panel(hwnd))?;
    wait("effective Studio group", || named(hwnd, "Studio ･ 45m"))?;
    press(hwnd, "Title details ･ Studio")?;
    wait("title popover", || {
        names(hwnd)
            .iter()
            .any(|s| s == "Design fixture")
            .then_some(())
    })?;
    key(hwnd, 27)?;
    wait("only title popover closes", || {
        (records_panel(hwnd).is_some() && !names(hwnd).iter().any(|s| s == "Design fixture"))
            .then_some(())
    })?;
    press(hwnd, "Title details ･ Studio")?;
    wait("title popover reopens", || named(hwnd, "Design fixture"))?;
    click(hwnd, "Title details ･ Studio")?;
    wait("title trigger collapses only the popover", || {
        (records_panel(hwnd).is_some() && !names(hwnd).iter().any(|s| s == "Design fixture"))
            .then_some(())
    })?;
    click(hwnd, "Previous day")?;
    wait("dialog date changed", || named(hwnd, "Studio ･ 30m"))?;
    assert!(records_panel(hwnd).is_some());
    click(hwnd, "Next day")?;
    wait("dialog date restored", || named(hwnd, "Studio ･ 45m"))?;
    Ok(())
}

pub(super) fn pan_to_start(hwnd: HWND, track_id: &str) -> Result<(), Error> {
    let track = wait("timeline track", || {
        controls(hwnd)
            .ok()?
            .into_iter()
            .find(|element| unsafe { element.CurrentAutomationId().is_ok_and(|id| id == track_id) })
    })?;
    unsafe {
        track.SetFocus()?;
    }
    key(hwnd, 36)?;
    Ok(())
}

fn hover_track(hwnd: HWND, track: &IUIAutomationElement, fraction: f64) -> Result<(), Error> {
    let rect = unsafe { track.CurrentBoundingRectangle()? };
    let mut point = windows::Win32::Foundation::POINT {
        x: rect.left + (f64::from(rect.right - rect.left) * fraction).round() as i32,
        y: (rect.top + rect.bottom) / 2,
    };
    unsafe {
        windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut point).ok()?;
        PostMessageW(
            Some(hwnd),
            WM_MOUSEMOVE,
            WPARAM(0),
            LPARAM(((point.y as isize) << 16) | point.x as isize),
        )?;
    }
    Ok(())
}

pub(super) fn check_zoom(hwnd: HWND) -> Result<(), Error> {
    press(hwnd, "Open timeline zoom")?;
    wait("app timeline lanes", || named(hwnd, "App lanes"))?;
    let today = Local::now().date_naive();
    let date = today.to_string();
    let previous = today.pred_opt().unwrap().to_string();
    let zoom_actions = [
        "Increase by one hour",
        "Previous day",
        &date,
        "Next day",
        "Currently showing Apps; switch to Categories",
    ];
    let mut last: Option<RECT> = None;
    for name in zoom_actions {
        let action = wait(name, || button(hwnd, name))?;
        assert_control_height(hwnd, &action, 28)?;
        let rect = unsafe { action.CurrentBoundingRectangle()? };
        if let Some(prev) = last {
            assert!(
                prev.right <= rect.left + 1 && (prev.top - rect.top).abs() <= 1,
                "zoom header control out of order or off row: {name}"
            );
        }
        last = Some(rect);
    }
    let close = wait("close zoom", || button(hwnd, "Close"))?;
    assert!(unsafe { close.CurrentBoundingRectangle()? }.bottom <= last.unwrap().top);
    press(hwnd, &date)?;
    wait("zoom date picker", || named(hwnd, "Select date"))?;
    key(hwnd, 27)?;
    wait("Escape keeps zoom open", || {
        (named(hwnd, "Select date").is_none() && named(hwnd, "App lanes").is_some()).then_some(())
    })?;
    key(hwnd, 13)?;
    wait("zoom date trigger regains focus", || {
        named(hwnd, "Select date")
    })?;
    key(hwnd, 37)?;
    key(hwnd, 13)?;
    wait("previous day loaded in zoom", || {
        button(hwnd, &previous).filter(|_| named(hwnd, "App lanes").is_some())
    })?;
    wait("previous day track", || named(hwnd, "Time window in hours"))?;
    let track = wait("previous day timeline", || {
        controls(hwnd).ok()?.into_iter().find(|el| unsafe {
            el.CurrentAutomationId()
                .is_ok_and(|id| id == "zoom-overview")
        })
    })?;
    unsafe { track.SetFocus()? };
    key(hwnd, 35)?;
    wait("previous day lane totals", || named(hwnd, "Studio ･ 30m"))?;
    click(hwnd, "Next day")?;
    wait("today loaded in zoom", || {
        button(hwnd, &date).filter(|_| named(hwnd, "App lanes").is_some())
    })?;
    click(hwnd, "Decrease by one hour")?;
    wait("three hour viewport", || named(hwnd, "3.0 h"))?;
    let slider = wait("zoom slider", || named(hwnd, "Time window in hours"))?;
    let range: IUIAutomationRangeValuePattern =
        unsafe { slider.GetCurrentPatternAs(UIA_RangeValuePatternId)? };
    let point = unsafe { slider.CurrentBoundingRectangle()? };
    let mut at = windows::Win32::Foundation::POINT {
        x: point.right - 2,
        y: (point.top + point.bottom) / 2,
    };
    unsafe {
        windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut at).ok()?;
        let pos = LPARAM(((at.y as isize) << 16) | at.x as isize);
        PostMessageW(Some(hwnd), WM_MOUSEMOVE, WPARAM(0), pos)?;
        PostMessageW(Some(hwnd), WM_LBUTTONDOWN, WPARAM(1), pos)?;
        PostMessageW(Some(hwnd), WM_LBUTTONUP, WPARAM(0), pos)?;
    }
    wait("pointer moves slider", || named(hwnd, "24.0 h"))?;
    unsafe {
        slider.SetFocus()?;
    }
    key(hwnd, 36)?;
    wait("slider home", || named(hwnd, "1.0 h"))?;
    for _ in 0..35 {
        key(hwnd, 39)?;
    }
    wait("slider updates window", || named(hwnd, "8.0 h"))?;
    unsafe {
        slider.SetFocus()?;
    }
    key(hwnd, 39)?;
    wait("keyboard adjusts slider", || named(hwnd, "8.2 h"))?;
    key(hwnd, 37)?;
    wait("slider reset", || named(hwnd, "8.0 h"))?;
    assert!((unsafe { range.CurrentValue()? } - 8.).abs() < 0.01);
    click(hwnd, "Currently showing Apps; switch to Categories")?;
    wait("category timeline lanes", || named(hwnd, "Category lanes"))?;
    click(hwnd, "Currently showing Categories; switch to Web")?;
    click(hwnd, "Currently showing Web; switch to Apps")?;
    wait("app lanes restored", || named(hwnd, "App lanes"))?;
    let track = wait("overview timeline", || {
        controls(hwnd).ok()?.into_iter().find(|el| unsafe {
            el.CurrentAutomationId()
                .is_ok_and(|id| id == "zoom-overview")
        })
    })?;
    unsafe {
        track.SetFocus()?;
    }
    key(hwnd, 36)?;
    wait("eight hour range", || named(hwnd, "00:00 – 08:00"))?;
    key(hwnd, 39)?;
    wait("keyboard pans window", || named(hwnd, "04:00 – 12:00"))?;
    wait("empty visible range", || {
        named(hwnd, "No records in this time range")
    })?;
    key(hwnd, 37)?;
    wait("keyboard restores range", || named(hwnd, "00:00 – 08:00"))?;
    let (lane, overview) = unsafe {
        (
            wait("visible lane total", || named(hwnd, "Studio ･ 45m"))?
                .CurrentBoundingRectangle()?,
            track.CurrentBoundingRectangle()?,
        )
    };
    assert!(
        (lane.left - overview.left).abs() <= 1 && (lane.right - overview.right).abs() <= 1,
        "zoom lane should span the overview width: lane {lane:?}, overview {overview:?}"
    );
    key(hwnd, 27)?;
    wait("zoom dismissed", || {
        named(hwnd, "App lanes").is_none().then_some(())
    })?;
    key(hwnd, 13)?;
    wait("zoom trigger regains focus", || named(hwnd, "App lanes"))?;
    click(hwnd, "Close")?;
    wait("close button dismisses zoom", || {
        named(hwnd, "App lanes").is_none().then_some(())
    })?;
    Ok(())
}

pub(super) fn check_app_detail(hwnd: HWND) -> Result<(), Error> {
    wait("default full-day detail", || named(hwnd, "24.0 h"))?;
    assert!(button(hwnd, "Title details").is_none());
    let slider = wait("detail slider", || named(hwnd, "Time window in hours"))?;
    unsafe {
        slider.SetFocus()?;
    }
    key(hwnd, 36)?;
    wait("detail minimum zoom", || named(hwnd, "1.0 h"))?;
    let track = wait("detail timeline", || {
        controls(hwnd).ok()?.into_iter().find(|el| unsafe {
            el.CurrentAutomationId()
                .is_ok_and(|id| id == "detail-timeline-track")
        })
    })?;
    unsafe {
        track.SetFocus()?;
    }
    key(hwnd, 35)?;
    wait("detail pans to day end", || named(hwnd, "23:00 – 24:00"))?;
    wait("records follow viewport", || {
        named(hwnd, "No activity for this item in the current time window")
    })?;
    assert!(button(hwnd, "Title details ･ Studio").is_none());
    key(hwnd, 36)?;
    wait("detail pans to day start", || named(hwnd, "00:00 – 01:00"))?;
    wait("records restored", || named(hwnd, "Studio ･ 45m"))?;
    hover_track(hwnd, &track, 0.25)?;
    wait("detail segment hover", || {
        controls(hwnd).ok()?.into_iter().find(|el| unsafe {
            el.CurrentControlType().ok() == Some(UIA_ToolTipControlTypeId)
                && el
                    .CurrentName()
                    .is_ok_and(|name| name.to_string().contains("Studio"))
        })
    })?;
    unsafe {
        slider.SetFocus()?;
    }
    key(hwnd, 35)?;
    wait("full-day restored", || named(hwnd, "24.0 h"))?;
    click(hwnd, "Decrease by one hour")?;
    wait("detail zoom saved", || named(hwnd, "23.0 h"))?;
    unsafe {
        track.SetFocus()?;
    }
    key(hwnd, 36)?;
    wait("saved zoom at day start", || named(hwnd, "00:00 – 23:00"))?;
    Ok(())
}
