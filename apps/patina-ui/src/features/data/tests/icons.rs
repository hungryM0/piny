use super::DataPage;
use crate::{
    client::Client,
    features::data::tests::{reads, trends},
};
use gpui_kit::{AppContext, TestAppContext, WindowOptions, test::TestWindowExt};
use patina_desktop_protocol::{FromWindow, Reply, WindowRequest};

const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGNQCeoBAAGgAQNhYOe6AAAAAElFTkSuQmCC";

#[gpui_kit::test]
fn app_detail_icons_are_drawable_on_entry(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (client, requests) = Client::test_connection();
    let (window, view) = cx.update(|cx| {
        gpui_kit::open_window(WindowOptions::default(), cx, |win, cx| {
            cx.new(|cx| DataPage::new(client.clone(), Default::default(), win, cx))
        })
        .unwrap()
    });
    let click = |cx: &mut TestAppContext, group: &'static str, index| {
        cx.update_window(window, |_, win, cx| {
            win.render_frame(cx);
            win.within(group).click(("segment", index), cx);
        })
        .unwrap();
        cx.run_until_parked();
    };
    cx.run_until_parked();
    for id in reads(&client, &requests) {
        client.test_answer(id, trends("Editor"));
    }
    cx.run_until_parked();
    click(cx, "data-view", 1usize);
    cx.update(|cx| assert!(!view.read(cx).frame.as_ref().unwrap().request.detailed));
    let icon_request = requests
        .try_iter()
        .find_map(|message| match message {
            FromWindow::Request(id, req) if matches!(*req, WindowRequest::Icons(_)) => Some(id),
            _ => None,
        })
        .unwrap();
    client.test_answer(
        icon_request,
        Reply::Icons(vec![("Editor".into(), PNG.into())]),
    );
    cx.run_until_parked();
    let app_icon = cx.update(|cx| {
        view.read(cx)
            .icon("Editor")
            .unwrap()
            .prepared()
            .unwrap()
            .pixels
            .clone()
    });
    assert!(app_icon.as_bytes(0).is_some());
}
