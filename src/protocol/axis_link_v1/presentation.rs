//! Axis Link presentation sequencing and client-owned projection.

use super::generated::{
    presentation_baseline, presentation_frame, Dimensions, PresentationBaseline,
    PresentationEncoding, PresentationFrame,
};

pub const MAX_GRAPHICS_BLOB_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PresentationError {
    InvalidDimensions,
    InvalidEncoding,
    InvalidContent,
    InvalidSequence,
    BaselineRequired,
    StaleFrame,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PresentationProjection {
    baseline_sequence: u64,
    frame_sequence: u64,
    dimensions: Option<Dimensions>,
    encoding: i32,
    semantic: Option<super::generated::SemanticGrid>,
    ansi: Vec<u8>,
    graphics: Vec<super::generated::GraphicPlacement>,
    baseline_required: bool,
}

impl PresentationProjection {
    pub fn apply_baseline(
        &mut self,
        baseline: PresentationBaseline,
    ) -> Result<(), PresentationError> {
        validate_baseline(&baseline)?;
        if baseline.sequence <= self.frame_sequence {
            return Err(PresentationError::StaleFrame);
        }
        self.baseline_sequence = baseline.sequence;
        self.frame_sequence = baseline.sequence;
        self.dimensions = baseline.dimensions;
        self.encoding = baseline.encoding;
        self.graphics = baseline.graphics;
        self.semantic = None;
        self.ansi.clear();
        match baseline.content {
            Some(presentation_baseline::Content::Semantic(grid)) => self.semantic = Some(grid),
            Some(presentation_baseline::Content::Ansi(bytes)) => self.ansi = bytes,
            None => return Err(PresentationError::InvalidContent),
        }
        self.baseline_required = false;
        Ok(())
    }

    pub fn apply_frame(&mut self, frame: PresentationFrame) -> Result<(), PresentationError> {
        if self.baseline_required || self.baseline_sequence == 0 {
            return Err(PresentationError::BaselineRequired);
        }
        if frame.sequence <= self.frame_sequence {
            return Err(PresentationError::StaleFrame);
        }
        let valid = frame.sequence == self.frame_sequence.saturating_add(1)
            && frame.baseline_sequence == self.baseline_sequence
            && frame.dimensions.as_ref() == self.dimensions.as_ref()
            && frame.encoding == self.encoding
            && validate_frame_content(&frame).is_ok();
        if !valid {
            self.baseline_required = true;
            return Err(PresentationError::BaselineRequired);
        }
        match frame.content {
            Some(presentation_frame::Content::Semantic(patch)) => {
                let Some(grid) = self.semantic.as_mut() else {
                    self.baseline_required = true;
                    return Err(PresentationError::BaselineRequired);
                };
                apply_semantic_patch(grid, patch, self.dimensions.as_ref().expect("validated"))?;
            }
            Some(presentation_frame::Content::Ansi(bytes)) => self.ansi = bytes,
            None => return Err(PresentationError::InvalidContent),
        }
        self.frame_sequence = frame.sequence;
        self.graphics = frame.graphics;
        Ok(())
    }

    pub fn require_baseline(&mut self) {
        self.baseline_required = true;
    }

    pub fn baseline_required(&self) -> bool {
        self.baseline_required || self.baseline_sequence == 0
    }

    pub fn frame_sequence(&self) -> u64 {
        self.frame_sequence
    }

    pub fn dimensions(&self) -> Option<&Dimensions> {
        self.dimensions.as_ref()
    }

    pub fn semantic(&self) -> Option<&super::generated::SemanticGrid> {
        self.semantic.as_ref()
    }

    pub fn ansi(&self) -> Option<&[u8]> {
        (self.encoding == PresentationEncoding::AnsiBytes as i32).then_some(self.ansi.as_slice())
    }

    pub fn graphics(&self) -> &[super::generated::GraphicPlacement] {
        &self.graphics
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PresentationPublisher {
    baseline_sequence: u64,
    frame_sequence: u64,
    dimensions: Option<Dimensions>,
    encoding: i32,
    baseline_required: bool,
}

impl PresentationPublisher {
    pub fn install_baseline(
        &mut self,
        baseline: &PresentationBaseline,
    ) -> Result<(), PresentationError> {
        validate_baseline(baseline)?;
        if baseline.sequence <= self.frame_sequence {
            return Err(PresentationError::InvalidSequence);
        }
        self.baseline_sequence = baseline.sequence;
        self.frame_sequence = baseline.sequence;
        self.dimensions = baseline.dimensions;
        self.encoding = baseline.encoding;
        self.baseline_required = false;
        Ok(())
    }

    pub fn accept_frame(&mut self, frame: &PresentationFrame) -> Result<(), PresentationError> {
        if self.baseline_required || self.baseline_sequence == 0 {
            return Err(PresentationError::BaselineRequired);
        }
        if frame.sequence != self.frame_sequence.saturating_add(1)
            || frame.baseline_sequence != self.baseline_sequence
            || frame.dimensions.as_ref() != self.dimensions.as_ref()
            || frame.encoding != self.encoding
        {
            self.baseline_required = true;
            return Err(PresentationError::BaselineRequired);
        }
        validate_frame_content(frame)?;
        self.frame_sequence = frame.sequence;
        Ok(())
    }

    pub fn require_baseline(&mut self) {
        self.baseline_required = true;
    }

    pub fn baseline_required(&self) -> bool {
        self.baseline_required || self.baseline_sequence == 0
    }
}

pub fn validate_baseline(baseline: &PresentationBaseline) -> Result<(), PresentationError> {
    let dimensions = baseline
        .dimensions
        .as_ref()
        .ok_or(PresentationError::InvalidDimensions)?;
    validate_dimensions(dimensions)?;
    if baseline.sequence == 0 {
        return Err(PresentationError::InvalidSequence);
    }
    let encoding = PresentationEncoding::try_from(baseline.encoding)
        .map_err(|_| PresentationError::InvalidEncoding)?;
    match (encoding, baseline.content.as_ref()) {
        (
            PresentationEncoding::SemanticCells,
            Some(presentation_baseline::Content::Semantic(grid)),
        ) if grid.cells.len() == dimensions.columns as usize * dimensions.rows as usize => {}
        (PresentationEncoding::AnsiBytes, Some(presentation_baseline::Content::Ansi(_))) => {}
        _ => return Err(PresentationError::InvalidContent),
    }
    validate_graphics(&baseline.graphics)
}

fn validate_frame_content(frame: &PresentationFrame) -> Result<(), PresentationError> {
    let dimensions = frame
        .dimensions
        .as_ref()
        .ok_or(PresentationError::InvalidDimensions)?;
    validate_dimensions(dimensions)?;
    if frame.sequence == 0 || frame.baseline_sequence == 0 {
        return Err(PresentationError::InvalidSequence);
    }
    let encoding = PresentationEncoding::try_from(frame.encoding)
        .map_err(|_| PresentationError::InvalidEncoding)?;
    match (encoding, frame.content.as_ref()) {
        (
            PresentationEncoding::SemanticCells,
            Some(presentation_frame::Content::Semantic(patch)),
        ) if patch.runs.iter().all(|run| {
            (run.start_index as usize).saturating_add(run.cells.len())
                <= dimensions.columns as usize * dimensions.rows as usize
        }) => {}
        (PresentationEncoding::AnsiBytes, Some(presentation_frame::Content::Ansi(_))) => {}
        _ => return Err(PresentationError::InvalidContent),
    }
    validate_graphics(&frame.graphics)
}

fn validate_dimensions(dimensions: &Dimensions) -> Result<(), PresentationError> {
    if dimensions.columns == 0 || dimensions.rows == 0 {
        Err(PresentationError::InvalidDimensions)
    } else {
        Ok(())
    }
}

fn validate_graphics(
    graphics: &[super::generated::GraphicPlacement],
) -> Result<(), PresentationError> {
    if graphics.iter().any(|graphic| {
        graphic.object_id.is_empty()
            || graphic.object_id.len() > 4096
            || graphic.width_cells == 0
            || graphic.height_cells == 0
    }) {
        Err(PresentationError::InvalidContent)
    } else {
        Ok(())
    }
}

fn apply_semantic_patch(
    grid: &mut super::generated::SemanticGrid,
    patch: super::generated::SemanticPatch,
    _dimensions: &Dimensions,
) -> Result<(), PresentationError> {
    for run in patch.runs {
        let start = run.start_index as usize;
        let end = start.saturating_add(run.cells.len());
        if end > grid.cells.len() {
            return Err(PresentationError::BaselineRequired);
        }
        grid.cells[start..end].clone_from_slice(&run.cells);
    }
    if patch.cursor.is_some() {
        grid.cursor = patch.cursor;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::axis_link_v1::generated::{
        presentation_baseline, presentation_frame, Cell, CellRun, SemanticGrid, SemanticPatch,
    };

    fn dimensions(columns: u32, rows: u32) -> Dimensions {
        Dimensions {
            columns,
            rows,
            pixel_width: 0,
            pixel_height: 0,
        }
    }

    fn baseline(sequence: u64, columns: u32, rows: u32) -> PresentationBaseline {
        PresentationBaseline {
            sequence,
            dimensions: Some(dimensions(columns, rows)),
            encoding: PresentationEncoding::SemanticCells as i32,
            content: Some(presentation_baseline::Content::Semantic(SemanticGrid {
                cells: vec![Cell::default(); (columns * rows) as usize],
                cursor: None,
            })),
            graphics: vec![],
        }
    }

    fn frame(sequence: u64, baseline_sequence: u64, columns: u32, rows: u32) -> PresentationFrame {
        PresentationFrame {
            sequence,
            baseline_sequence,
            dimensions: Some(dimensions(columns, rows)),
            encoding: PresentationEncoding::SemanticCells as i32,
            content: Some(presentation_frame::Content::Semantic(SemanticPatch {
                runs: vec![CellRun {
                    start_index: 0,
                    cells: vec![Cell {
                        text: "x".into(),
                        ..Default::default()
                    }],
                }],
                cursor: None,
            })),
            graphics: vec![],
        }
    }

    #[test]
    fn gap_resize_and_encoding_switch_require_complete_baseline() {
        let mut client = PresentationProjection::default();
        client.apply_baseline(baseline(1, 2, 2)).unwrap();
        client.apply_frame(frame(2, 1, 2, 2)).unwrap();
        assert_eq!(client.semantic().unwrap().cells[0].text, "x");

        assert_eq!(
            client.apply_frame(frame(4, 1, 2, 2)),
            Err(PresentationError::BaselineRequired)
        );
        assert!(client.baseline_required());
        assert_eq!(
            client.apply_frame(frame(3, 1, 2, 2)),
            Err(PresentationError::BaselineRequired)
        );

        client.apply_baseline(baseline(5, 3, 1)).unwrap();
        assert_eq!(client.dimensions(), Some(&dimensions(3, 1)));
        let mut switched = frame(6, 5, 3, 1);
        switched.encoding = PresentationEncoding::AnsiBytes as i32;
        switched.content = Some(presentation_frame::Content::Ansi(b"screen".to_vec()));
        assert_eq!(
            client.apply_frame(switched),
            Err(PresentationError::BaselineRequired)
        );
    }

    #[test]
    fn publisher_rejects_frame_without_baseline_and_non_monotonic_frames() {
        let mut publisher = PresentationPublisher::default();
        assert_eq!(
            publisher.accept_frame(&frame(2, 1, 2, 2)),
            Err(PresentationError::BaselineRequired)
        );
        publisher.install_baseline(&baseline(1, 2, 2)).unwrap();
        publisher.accept_frame(&frame(2, 1, 2, 2)).unwrap();
        assert_eq!(
            publisher.accept_frame(&frame(2, 1, 2, 2)),
            Err(PresentationError::BaselineRequired)
        );
    }

    #[test]
    fn semantic_baseline_must_cover_dimensions_exactly() {
        let mut invalid = baseline(1, 2, 2);
        let Some(presentation_baseline::Content::Semantic(grid)) = invalid.content.as_mut() else {
            unreachable!()
        };
        grid.cells.pop();
        assert_eq!(
            validate_baseline(&invalid),
            Err(PresentationError::InvalidContent)
        );
    }
}
