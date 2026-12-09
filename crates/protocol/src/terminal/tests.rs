use super::{CURSOR, Decoder, Event, Geometry, GridSize, INITIAL_SIZE, Input, Position};
use crate::frame;
use anyhow::Result;

#[test]
fn size_claims_carry_no_input_key_or_replay_position() -> Result<()> {
    use super::{Claim, ControlState, SIZE_CLAIM, SIZE_STATE};
    let mut decoder = Decoder::default();
    for (claim, byte) in [(Claim::Request, 0), (Claim::Take, 1), (Claim::Release, 2)] {
        let mut wire = Vec::new();
        Input::ClaimSize(claim).write(&mut wire)?;
        assert_eq!(
            frame::read_frame(&mut wire.as_slice())?,
            (SIZE_CLAIM, vec![byte])
        );
        assert_eq!(Claim::action(byte), Some(claim));
    }
    assert_eq!(Claim::action(3), None);
    assert!(matches!(
        decoder.receive(SIZE_STATE, vec![2])?,
        Some(Event::SizeControl(ControlState::Controlling))
    ));
    assert!(decoder.receive(SIZE_STATE, vec![3]).is_err());
    assert!(decoder.receive(SIZE_STATE, vec![2, 0]).is_err());
    Ok(())
}

#[test]
fn viewer_writes_rows_before_columns() -> Result<()> {
    let grid = GridSize {
        columns: 132,
        rows: 43,
    };
    let mut stream = Vec::new();
    Input::Resize(grid.try_into().unwrap()).write(&mut stream)?;
    assert_eq!(
        frame::read_frame(&mut stream.as_slice())?,
        (b's', vec![0, 43, 0, 132, 0, 9, 0, 19])
    );

    assert_eq!(GridSize::decode(&[0, 43, 0, 132]), None);
    assert_eq!(GridSize::decode(&[0, 43, 0, 132, 0, 9, 0, 19, 0]), None);
    Ok(())
}

#[test]
fn wire_dimensions_follow_session_grid_bounds() -> Result<()> {
    let origin = Position::new([1; 16], 0);
    let edges = |initial, max| [0, 1, initial, 255, 256, max, max + 1, u16::MAX];
    for rows in edges(GridSize::INITIAL.rows, GridSize::MAX.rows) {
        for columns in edges(GridSize::INITIAL.columns, GridSize::MAX.columns) {
            let grid = GridSize { columns, rows };
            let valid = Geometry::checked(columns, rows);
            let [a, b] = rows.to_be_bytes();
            let [c, d] = columns.to_be_bytes();
            let bytes = [a, b, c, d, 0, 9, 0, 19];
            let bounded = grid.clamped();
            assert_eq!(bounded.rows, rows.clamp(1, GridSize::MAX.rows));
            assert_eq!(bounded.columns, columns.clamp(1, GridSize::MAX.columns));
            assert_eq!(GridSize::decode(&bytes), valid);
            if let Some(grid) = valid {
                assert_eq!(GridSize::encode(grid), bytes);
            }

            let mut decoder = Decoder::default();
            decoder.receive(CURSOR, origin.encode().to_vec())?;
            for op in [INITIAL_SIZE, b's'] {
                let result = decoder.receive(op, bytes.to_vec());
                if let Some(grid) = valid {
                    assert!(
                        matches!(result?, Some(Event::Resized(size)) if size == grid),
                        "{grid:?}"
                    );
                } else {
                    assert!(result.is_err(), "{grid:?}");
                }

                if op == INITIAL_SIZE {
                    assert!(decoder.receive(INITIAL_SIZE, bytes.to_vec()).is_err());
                    decoder.receive(b'r', vec![])?;
                    assert!(decoder.receive(INITIAL_SIZE, bytes.to_vec()).is_err());
                }
                assert_eq!(
                    decoder.position().unwrap().0.revision(),
                    u64::from(valid.is_some() && op == b's')
                );
            }
        }
    }
    Ok(())
}
