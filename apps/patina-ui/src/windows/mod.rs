mod caption;
pub(crate) mod eyedropper;
pub(crate) mod main;
pub(crate) mod mini;
pub(crate) mod placement;

use crate::{windows::main::MainWindow, windows::mini::Mini};
use gpui_kit::{
    AnyWindowHandle, App, AsyncApp, GraphicalEnvironment, WeakEntity, WindowingRequest,
};

use patina_desktop_protocol::MainTarget;
use std::rc::Rc;

#[derive(Default)]
pub(crate) struct AppWindows {
    main: Option<(AnyWindowHandle, WeakEntity<MainWindow>)>,
    mini: Option<(AnyWindowHandle, WeakEntity<Mini>)>,
}

impl AppWindows {
    pub(crate) async fn open_mini(
        &mut self,
        focus: bool,
        preferences: patina_activity_model::views::mini::MiniPreferences,
        client: &Rc<crate::client::Client>,
        cx: &AsyncApp,
    ) {
        if let Some((handle, entity)) = &self.mini {
            let reopened = cx.update(|cx| {
                handle
                    .update(cx, |_, window, cx| {
                        let Some(view) = entity.upgrade() else {
                            return false;
                        };
                        view.update(cx, |mini, cx| mini.reopen(focus, window, cx));
                        true
                    })
                    .unwrap_or(false)
            });
            if reopened {
                return;
            }
        }
        if !attach_graphics(cx).await {
            return;
        }
        cx.update(|cx| {
            self.mini = match Mini::open(cx, client.clone(), focus, preferences) {
                Ok(window) => Some(window),
                Err(error) => {
                    eprintln!("open Mini: {error:#}");

                    None
                }
            };
        });
    }

    pub(crate) async fn open_main(
        &mut self,
        client: &Rc<crate::client::Client>,
        target: MainTarget,
        cx: &AsyncApp,
    ) {
        if let Some((handle, view)) = &self.main
            && cx
                .update(|cx| {
                    handle.update(cx, |_, window, cx| {
                        view.update(cx, |main, cx| main.reopen(target, window, cx))
                    })
                })
                .is_ok_and(|updated| updated.is_ok())
        {
            return;
        }
        if !attach_graphics(cx).await {
            return;
        }
        self.main = cx.update(|cx| {
            MainWindow::open_at(cx, client.clone(), target)
                .inspect_err(|error| eprintln!("open main window: {error:#}"))
                .ok()
        });
    }

    pub(crate) fn pause_changed(&self, cx: &mut App) {
        if let Some((handle, view)) = &self.main {
            let _ = handle.update(cx, |_, window, cx| {
                if window.is_window_active() {
                    let _ = view.update(cx, |main, cx| main.refresh(cx));
                }
            });
        }
        self.recording_changed(cx);
    }

    pub(crate) fn recording_changed(&self, cx: &mut App) {
        if let Some((_, view)) = &self.mini {
            let _ = view.update(cx, |mini, cx| mini.recording_changed(cx));
        }
    }
}

pub(crate) fn handle_close(window: &gpui_kit::Window, cx: &App) {
    // GPUI revokes its OLE drop target during teardown. Let it do so before Win32 destroys the HWND.
    window.on_window_should_close(cx, |window, _| {
        window.remove_window();
        false
    });
}

async fn attach_graphics(cx: &AsyncApp) -> bool {
    let attach = cx.update(|cx| {
        cx.graphical_environment().is_none().then(|| {
            cx.request_windowing(WindowingRequest::Windowed(GraphicalEnvironment::detect()))
        })
    });
    if let Some(task) = attach
        && let Err(error) = task.await
    {
        eprintln!("attach graphics: {error:#}");
        return false;
    }
    true
}
