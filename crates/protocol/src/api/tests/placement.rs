use crate::api::catalog::{CatalogVersion, PlacementReceipt};
use crate::api::framing;
use crate::api::framing::COMMAND;
use crate::api::request::{ApiRequest, WindowRequest};
use crate::api::window::{
    FloatingBounds, FloatingPane, MAX_FLOATING_PANES, SplitAxis, SplitRatio, TiledLayout,
    WindowFocus, WindowLayout, WindowView,
};
use crate::frame::{self, FRAME_LIMIT};
use crate::terminal::Address;
use anyhow::Result;
use serde_json::json;

#[test]
fn pane_filter_preserves_exact_and_manual_ratios() -> Result<()> {
    let original: WindowLayout<String> = serde_json::from_str(
        r#"{
        "name": "compilers",
        "blocks": ["left", "middle", "right"],
        "tree": {"k":"s","d":"x","r":0.5,"e":true,"a":{"k":"p","i":0},"b":{
            "k":"s","d":"x","r":0.33,"a":{"k":"p","i":1},"b":{"k":"p","i":2}
        }},
        "floating": [{"i":1,"s":[2],"m":true,"b":{"x":1,"y":2,"w":30,"h":40}}]
    }"#,
    )?;

    let tab = original.visible(|_| true).unwrap();
    tab.validate()?;
    let tree = &tab.tree;
    let TiledLayout::Split { ratio, second, .. } = tree else {
        panic!("Lost the split with all panes visible");
    };
    assert_eq!(ratio.percent(), 33);
    assert_eq!(tree.split_ratio(), Some((1, 3)));
    assert_eq!(second.split_ratio(), Some((330_000, 1_000_000)));

    let tab = tab.visible(|name| name != "middle").unwrap();
    assert!(original.visible(|_| false).is_none());
    tab.validate()?;
    assert_eq!(tab.blocks, ["left", "right"]);
    assert_eq!(tab.tree.split_ratio(), Some((1, 2)));
    assert_eq!(
        tab.floating,
        [FloatingPane {
            pane: 1,
            splits: Vec::new(),
            ..original.floating[0].clone()
        }]
    );

    let tab = tab.visible(|name| name == "right").unwrap();
    tab.validate()?;
    assert_eq!(tab.tree, TiledLayout::Pane { pane: 0 });
    assert_eq!(tab.floating, []);
    Ok(())
}

#[test]
fn full_shared_layout_round_trips_as_one_bounded_message() -> Result<()> {
    fn split(start: u8, count: u8) -> TiledLayout {
        if count == 1 {
            return TiledLayout::Pane { pane: start };
        }

        let half = count / 2;
        TiledLayout::join(
            SplitAxis::Horizontal,
            SplitRatio::HALF,
            true,
            split(start, half),
            split(start + half, count - half),
        )
    }

    let layout = split(0, 128);
    assert!(layout.valid_for(128));
    assert!(!layout.valid_for(127));
    assert!(!layout.valid_for(129));
    assert!(!layout.valid_for(0));
    assert!(!split(0, 127).valid_for(128));
    let tab = WindowLayout {
        name: char::from(92u8).to_string().repeat(64),
        automatic_name: false,
        blocks: (0..128).map(|index| format!("{index:064}")).collect(),
        tree: layout,
        floating: (128 - u8::try_from(MAX_FLOATING_PANES)?..128)
            .map(|pane| FloatingPane {
                splits: Vec::new(),
                pane,
                bounds: FloatingBounds {
                    x: u16::MAX,
                    y: u16::MAX,
                    width: u16::MAX,
                    height: u16::MAX,
                },
                minimized: true,
            })
            .collect(),
    };

    let mut frame = Vec::new();
    let mut ids = (1..=128_u8).map(|id| Address::decode(&[id; 48]).unwrap());
    let proposed = tab.clone().map_blocks(|_| ids.next().unwrap());
    framing::write_command(
        &mut frame,
        &ApiRequest::Window(WindowRequest::Create {
            id: "9".repeat(32).parse().unwrap(),
            layout: proposed.clone(),
            before: None,
        }),
    )?;
    let mut stream = frame.as_slice();
    let (op, first) = frame::read_frame(&mut stream)?;
    assert_eq!(op, COMMAND);
    assert!(frame.len() > FRAME_LIMIT);
    let ApiRequest::Window(WindowRequest::Create {
        layout: received, ..
    }) = framing::read_command(&mut stream, first)?
    else {
        panic!("unexpected command")
    };
    assert_eq!(received, proposed);
    assert_eq!(stream, &[] as &[u8]);

    let mut index = 0_u8;
    let placed = tab.map_blocks(|_| {
        index += 1;
        Address::decode(&[index; 48]).unwrap().block
    });
    check_full_launch(placed)?;
    Ok(())
}

fn check_full_launch(tab: WindowLayout) -> Result<()> {
    use crate::RequestId;
    use crate::api::block::{PaneTarget, TerminalBinding};
    use crate::api::framing::launch;
    use crate::terminal::{CURSOR, Geometry, Position};
    let id = "0123456789abcdef0123456789abcdef".parse().unwrap();
    let request_id = RequestId::new([3; 16]).unwrap();
    let request = launch::Request::new(
        "01".repeat(16).parse().unwrap(),
        request_id,
        PaneTarget::NewWindow {
            id,
            session: None,
            inherit_from: None,
        },
        None,
        Geometry::INITIAL,
    );
    let receipt = PlacementReceipt {
        terminal: TerminalBinding {
            name: format!("shell-{id}"),
            process: Address::decode(&[1; 48])?,
        },
        destination: WindowView {
            focus: WindowFocus::new(Address::decode(&[1; 48])?.block),
            id,
            layout: tab,
            session: Some("f".repeat(32).parse().unwrap()),
        },
        version: CatalogVersion {
            epoch: "01".repeat(16).parse().unwrap(),
            revision: u64::MAX,
        },
    };
    receipt.validate()?;
    let mut bytes = Vec::new();
    launch::acknowledge(&mut bytes, request_id, receipt.clone())?;
    frame::write_frame(&mut bytes, CURSOR, &Position::new([2; 16], 3).encode())?;
    let received = request.receive(&mut bytes.as_slice())?;
    assert_eq!(received.placement, receipt);
    Ok(())
}

#[test]
fn a_host_tab_must_have_a_layout() {
    let untyped = json!({
        "id": "a".repeat(32),
        "layout": {"name": "Terminal", "blocks": ["main"]}
    });
    serde_json::from_value::<WindowView>(untyped).unwrap_err();
}
