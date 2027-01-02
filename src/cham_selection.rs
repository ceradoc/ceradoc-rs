//! Resolver for the CHAM selection reference algebra (`@range:…`).
//!
//! Pure: reads a document context (text blocks, markers, text sections,
//! annotation section entry counts) and never mutates it. Offsets are
//! zero-based UTF-16 code units, matching marker offsets (CHAM §07).

use crate::cham_target::{RangeRef, RangeSelection, SelectionOperand};

pub(crate) const CHAM013: &str = "CHAM013";
pub(crate) const CHAM014: &str = "CHAM014";
pub(crate) const CHAM015: &str = "CHAM015";
pub(crate) const CHAM016: &str = "CHAM016";

#[derive(Debug, Clone)]
pub(crate) struct SelectionError {
    pub code: &'static str,
    #[allow(dead_code)]
    pub reason: &'static str,
    pub message: String,
}

fn fail(code: &'static str, reason: &'static str, message: impl Into<String>) -> SelectionError {
    SelectionError {
        code,
        reason,
        message: message.into(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SelectionSpace {
    Text,
    Title,
    Notes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SelectionSegment {
    pub block: usize,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedSelection {
    pub space: SelectionSpace,
    pub segments: Vec<SelectionSegment>,
}

#[derive(Debug, Clone)]
pub(crate) struct SelectionBlock {
    pub text: String,
    pub display: String,
}

#[derive(Debug, Clone)]
pub(crate) struct SelectionMarker {
    pub id: i64,
    pub block_index: i64,
    pub offset: i64,
    pub length: i64,
}

#[derive(Debug, Clone)]
pub(crate) struct SelectionTextSection {
    pub index: i64,
    pub start_block: i64,
    pub end_block: i64,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct SelectionContext {
    pub blocks: Vec<SelectionBlock>,
    pub markers: Vec<SelectionMarker>,
    pub text_sections: Vec<SelectionTextSection>,
    pub section_entry_counts: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Position {
    block: usize,
    offset: usize,
}

#[derive(Debug, Clone)]
struct ResolvedRef {
    space: SelectionSpace,
    start: Option<Position>,
    end: Option<Position>,
}

pub(crate) fn utf16_len(text: &str) -> usize {
    text.chars().map(|c| c.len_utf16()).sum()
}

pub(crate) fn utf16_to_char_index(text: &str, units: usize) -> usize {
    if units == 0 {
        return 0;
    }
    let mut acc = 0usize;
    for (index, c) in text.chars().enumerate() {
        if acc >= units {
            return index;
        }
        acc += c.len_utf16();
    }
    text.chars().count()
}

pub(crate) fn utf16_boundary(text: &str, offset: usize) -> bool {
    if offset == 0 {
        return true;
    }
    let mut acc = 0usize;
    for c in text.chars() {
        acc += c.len_utf16();
        if acc == offset {
            return true;
        }
        if acc > offset {
            return false;
        }
    }
    false
}

fn compare_positions(left: Position, right: Position) -> std::cmp::Ordering {
    left.block
        .cmp(&right.block)
        .then(left.offset.cmp(&right.offset))
}

fn text_span(block: usize, start: usize, end: usize) -> ResolvedRef {
    let start_pos = Position {
        block,
        offset: start,
    };
    let end_pos = Position {
        block,
        offset: end,
    };
    ResolvedRef {
        space: SelectionSpace::Text,
        start: Some(start_pos),
        end: Some(end_pos),
    }
}

fn block_record<'a>(
    context: &'a SelectionContext,
    block: Option<i64>,
) -> Result<&'a SelectionBlock, SelectionError> {
    let Some(block) = block else {
        return Err(fail(CHAM013, "invalid-ref", "selection reference is missing its block index"));
    };
    if block < 0 || block as usize >= context.blocks.len() {
        return Err(fail(
            CHAM014,
            "out-of-range",
            format!(
                "Target references non-existent text block {block} (max {})",
                context.blocks.len() as i64 - 1
            ),
        ));
    }
    Ok(&context.blocks[block as usize])
}

fn block_text(context: &SelectionContext, block: Option<i64>) -> Result<&str, SelectionError> {
    block_record(context, block).map(|record| record.text.as_str())
}

fn checked_offset(
    text: &str,
    block: usize,
    offset: Option<i64>,
) -> Result<usize, SelectionError> {
    let Some(offset) = offset else {
        return Err(fail(CHAM013, "invalid-ref", "character reference is missing its offset"));
    };
    if offset < 0 {
        return Err(fail(
            CHAM014,
            "out-of-range",
            format!("Character offset {offset} out of range in block {block}"),
        ));
    }
    let offset = offset as usize;
    let total = utf16_len(text);
    if offset > total {
        return Err(fail(
            CHAM014,
            "out-of-range",
            format!("Character offset {offset} out of range in block {block} (length {total})"),
        ));
    }
    if !utf16_boundary(text, offset) {
        return Err(fail(
            CHAM014,
            "invalid-offset",
            format!("Character offset {offset} in block {block} falls inside a surrogate pair"),
        ));
    }
    Ok(offset)
}

fn find_occurrences(text: &str, quote: &str) -> Vec<usize> {
    let hay: Vec<char> = text.chars().collect();
    let needle: Vec<char> = quote.chars().collect();
    if needle.is_empty() || needle.len() > hay.len() {
        return Vec::new();
    }
    let mut matches = Vec::new();
    for index in 0..=(hay.len() - needle.len()) {
        if hay[index..index + needle.len()] == needle[..] {
            matches.push(index);
        }
    }
    matches
}

fn resolve_ref(context: &SelectionContext, reference: &RangeRef) -> Result<ResolvedRef, SelectionError> {
    match reference.kind.as_str() {
        "block" => {
            let text = block_text(context, reference.block)?;
            let length = utf16_len(text);
            let block = reference.block.unwrap() as usize;
            Ok(text_span(block, 0, length))
        }
        "char" => {
            let text = block_text(context, reference.block)?;
            let block = reference.block.unwrap();
            let offset = checked_offset(text, block as usize, reference.offset)?;
            let point = Position {
                block: block as usize,
                offset,
            };
            Ok(ResolvedRef {
                space: SelectionSpace::Text,
                start: Some(point),
                end: Some(point),
            })
        }
        "line" => {
            let record = block_record(context, reference.block)?;
            let block = reference.block.unwrap() as usize;
            let display = if record.display.is_empty() && !record.text.is_empty() {
                record.text.as_str()
            } else {
                record.display.as_str()
            };
            let lines: Vec<&str> = display.split('\n').collect();
            let line = reference.line.unwrap_or(-1);
            if line < 0 || line as usize >= lines.len() {
                return Err(fail(
                    CHAM014,
                    "out-of-range",
                    format!(
                        "Line {line} out of range in block {block} ({} lines)",
                        lines.len()
                    ),
                ));
            }
            let offset: usize = lines[..line as usize].iter().map(|l| utf16_len(l)).sum();
            let end = offset + utf16_len(lines[line as usize]);
            Ok(text_span(block, offset, end))
        }
        "marker" => {
            let Some(marker_id) = reference.marker_id else {
                return Err(fail(CHAM013, "invalid-ref", "marker reference is missing its marker id"));
            };
            let Some(marker) = context.markers.iter().find(|marker| marker.id == marker_id) else {
                return Err(fail(
                    CHAM014,
                    "missing-marker",
                    format!("Marker {{{marker_id}}} not found in primary text"),
                ));
            };
            if marker.length <= 0 {
                return Err(fail(
                    CHAM015,
                    "empty-selection",
                    format!("Marker {{{marker_id}}} is empty and cannot be a range reference"),
                ));
            }
            let text = block_text(context, Some(marker.block_index))?;
            let block = marker.block_index as usize;
            let start = checked_offset(text, block, Some(marker.offset))?;
            let end = checked_offset(text, block, Some(marker.offset + marker.length))?;
            if end <= start {
                return Err(fail(
                    CHAM015,
                    "empty-selection",
                    format!("Marker {{{marker_id}}} is empty and cannot be a range reference"),
                ));
            }
            Ok(text_span(block, start, end))
        }
        "section" => {
            let Some(index) = reference.section else {
                return Err(fail(CHAM013, "invalid-ref", "section reference is missing its index"));
            };
            let Some(section) = context.text_sections.iter().find(|s| s.index == index) else {
                return Err(fail(
                    CHAM014,
                    "missing-section",
                    format!("Section target references missing text section {index}"),
                ));
            };
            if section.end_block <= section.start_block {
                return Err(fail(
                    CHAM015,
                    "empty-selection",
                    format!("Text section {index} is empty"),
                ));
            }
            let first = section.start_block;
            let last = section.end_block - 1;
            block_record(context, Some(first))?;
            let last_text = block_text(context, Some(last))?;
            Ok(ResolvedRef {
                space: SelectionSpace::Text,
                start: Some(Position {
                    block: first as usize,
                    offset: 0,
                }),
                end: Some(Position {
                    block: last as usize,
                    offset: utf16_len(last_text),
                }),
            })
        }
        "quote" => {
            let Some(quote) = reference.quote.as_deref() else {
                return Err(fail(CHAM013, "invalid-ref", "quote reference is missing its text"));
            };
            if quote.is_empty() {
                return Err(fail(CHAM013, "invalid-ref", "quote reference is empty"));
            }
            let mut candidates: Vec<(usize, usize, usize)> = Vec::new();
            for (index, block) in context.blocks.iter().enumerate() {
                if let Some(hint) = reference.block {
                    if hint != index as i64 {
                        continue;
                    }
                }
                let chars: Vec<char> = block.text.chars().collect();
                for char_index in find_occurrences(&block.text, quote) {
                    let start: usize = chars[..char_index].iter().map(|c| c.len_utf16()).sum();
                    let end: usize = chars[..char_index + quote.chars().count()]
                        .iter()
                        .map(|c| c.len_utf16())
                        .sum();
                    candidates.push((index, start, end));
                }
            }
            if candidates.is_empty() {
                let hint = reference
                    .block
                    .map(|block| format!(" in block {block}"))
                    .unwrap_or_default();
                return Err(fail(
                    CHAM014,
                    "unresolved-text",
                    format!("Text quote not found{hint}: {quote:?}"),
                ));
            }
            if candidates.len() > 1 {
                return Err(fail(
                    CHAM014,
                    "ambiguous-text",
                    format!(
                        "Text quote is ambiguous ({} matches): {quote:?}",
                        candidates.len()
                    ),
                ));
            }
            let (block, start, end) = candidates[0];
            Ok(text_span(block, start, end))
        }
        "piece" => {
            if context.blocks.is_empty() {
                return Err(fail(
                    CHAM015,
                    "empty-selection",
                    "Piece target requires at least one text block",
                ));
            }
            let last = context.blocks.len() - 1;
            let length = utf16_len(&context.blocks[last].text);
            Ok(ResolvedRef {
                space: SelectionSpace::Text,
                start: Some(Position { block: 0, offset: 0 }),
                end: Some(Position {
                    block: last,
                    offset: length,
                }),
            })
        }
        "title" => Ok(ResolvedRef {
            space: SelectionSpace::Title,
            start: None,
            end: None,
        }),
        "note" => {
            let Some(section_index) = reference.section else {
                return Err(fail(CHAM013, "invalid-ref", "note reference is missing its section index"));
            };
            let Some(entry_index) = reference.entry else {
                return Err(fail(CHAM013, "invalid-ref", "note reference is missing its entry index"));
            };
            if section_index < 0 || entry_index < 0 {
                return Err(fail(
                    CHAM014,
                    "out-of-range",
                    format!("Annotation entry note:{section_index}:{entry_index} does not exist"),
                ));
            }
            let section = context.section_entry_counts.get(section_index as usize);
            let Some(entry_count) = section else {
                return Err(fail(
                    CHAM014,
                    "out-of-range",
                    format!("Annotation section {section_index} does not exist"),
                ));
            };
            if entry_index as usize >= *entry_count {
                return Err(fail(
                    CHAM014,
                    "out-of-range",
                    format!("Annotation entry note:{section_index}:{entry_index} does not exist"),
                ));
            }
            Ok(ResolvedRef {
                space: SelectionSpace::Notes,
                start: None,
                end: None,
            })
        }
        "extension" => {
            let name = reference.extension_name.as_deref().unwrap_or("");
            let suffix = reference
                .args
                .as_deref()
                .map(|args| {
                    args.split(':')
                        .filter(|part| !part.is_empty())
                        .map(|part| format!(":{part}"))
                        .collect::<String>()
                })
                .unwrap_or_default();
            Err(fail(
                CHAM013,
                "unsupported-ref",
                format!("Unsupported extension reference x-{name}{suffix}"),
            ))
        }
        other => Err(fail(
            CHAM013,
            "invalid-ref",
            format!("Unknown selection reference kind {other:?}"),
        )),
    }
}

fn resolve_operand(
    context: &SelectionContext,
    operand: &SelectionOperand,
) -> Result<ResolvedRef, SelectionError> {
    let resolved = resolve_ref(context, &operand.reference)?;
    let Some(edge) = operand.edge.as_deref() else {
        return Ok(resolved);
    };
    if resolved.space != SelectionSpace::Text {
        return Err(fail(
            CHAM016,
            "mixed-space",
            format!("{edge} edge is only valid on text-space references"),
        ));
    }
    let point = match edge {
        "start" => resolved.start,
        "end" => resolved.end,
        other => {
            return Err(fail(
                CHAM013,
                "invalid-ref",
                format!("Unknown selection edge {other:?}"),
            ))
        }
    };
    Ok(ResolvedRef {
        space: SelectionSpace::Text,
        start: point,
        end: point,
    })
}

fn normalize_text_selection(
    context: &SelectionContext,
    from: Position,
    to: Position,
) -> Result<ResolvedSelection, SelectionError> {
    let mut segments = Vec::new();
    if from.block == to.block {
        segments.push(SelectionSegment {
            block: from.block,
            start: from.offset,
            end: to.offset,
        });
    } else {
        let first_text = block_text(context, Some(from.block as i64))?;
        let first_len = utf16_len(first_text);
        if from.offset < first_len {
            segments.push(SelectionSegment {
                block: from.block,
                start: from.offset,
                end: first_len,
            });
        }
        for block in (from.block + 1)..to.block {
            let text = block_text(context, Some(block as i64))?;
            let length = utf16_len(text);
            if length > 0 {
                segments.push(SelectionSegment {
                    block,
                    start: 0,
                    end: length,
                });
            }
        }
        if to.offset > 0 {
            block_text(context, Some(to.block as i64))?;
            segments.push(SelectionSegment {
                block: to.block,
                start: 0,
                end: to.offset,
            });
        }
    }
    if segments.is_empty() {
        return Err(fail(CHAM015, "empty-selection", "Range selection is empty"));
    }
    Ok(ResolvedSelection {
        space: SelectionSpace::Text,
        segments,
    })
}

fn selection_to_resolved(
    context: &SelectionContext,
    selection: &ResolvedRef,
) -> Result<ResolvedSelection, SelectionError> {
    match selection.space {
        SelectionSpace::Title => Ok(ResolvedSelection {
            space: SelectionSpace::Title,
            segments: Vec::new(),
        }),
        SelectionSpace::Notes => Ok(ResolvedSelection {
            space: SelectionSpace::Notes,
            segments: Vec::new(),
        }),
        SelectionSpace::Text => {
            let Some(from) = selection.start else {
                return Err(fail(CHAM015, "empty-selection", "Range selection is empty"));
            };
            let Some(to) = selection.end else {
                return Err(fail(CHAM015, "empty-selection", "Range selection is empty"));
            };
            match compare_positions(from, to) {
                std::cmp::Ordering::Greater => Err(fail(
                    CHAM015,
                    "invalid-range",
                    "Range start is after range end",
                )),
                std::cmp::Ordering::Equal => {
                    Err(fail(CHAM015, "empty-selection", "Range selection is empty"))
                }
                std::cmp::Ordering::Less => normalize_text_selection(context, from, to),
            }
        }
    }
}

pub(crate) fn resolve_range(
    context: &SelectionContext,
    selection: &RangeSelection,
) -> Result<ResolvedSelection, SelectionError> {
    let start = resolve_operand(context, &selection.start)?;
    let Some(end_operand) = &selection.end else {
        return selection_to_resolved(context, &start);
    };
    let end = resolve_operand(context, end_operand)?;
    if start.space != SelectionSpace::Text || end.space != SelectionSpace::Text {
        let label = |space: SelectionSpace| match space {
            SelectionSpace::Text => "text",
            SelectionSpace::Title => "title",
            SelectionSpace::Notes => "notes",
        };
        return Err(fail(
            CHAM016,
            "mixed-space",
            format!(
                "Range endpoints must both be in the text space (got {} and {})",
                label(start.space),
                label(end.space)
            ),
        ));
    }
    let from = start.start.unwrap();
    let to = end.end.unwrap();
    match compare_positions(from, to) {
        std::cmp::Ordering::Greater => Err(fail(
            CHAM015,
            "invalid-range",
            "Range start is after range end",
        )),
        std::cmp::Ordering::Equal => {
            Err(fail(CHAM015, "empty-selection", "Range selection is empty"))
        }
        std::cmp::Ordering::Less => normalize_text_selection(context, from, to),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cham_target::parse_range_exact;

    fn context() -> SelectionContext {
        SelectionContext {
            blocks: vec![
                SelectionBlock {
                    text: "第一段甲乙丙丁戊。".to_string(),
                    display: "第一段甲乙丙丁戊。".to_string(),
                },
                SelectionBlock {
                    text: "第二段己庚辛壬癸。".to_string(),
                    display: "第二段己庚
辛壬癸。".to_string(),
                },
                SelectionBlock {
                    text: "第三段子丑寅卯辰。".to_string(),
                    display: "第三段子丑寅卯辰。".to_string(),
                },
                SelectionBlock {
                    text: "第四段天地玄黃。".to_string(),
                    display: "第四段天地玄黃。".to_string(),
                },
            ],
            markers: vec![
                SelectionMarker {
                    id: 1,
                    block_index: 0,
                    offset: 3,
                    length: 3,
                },
                SelectionMarker {
                    id: 2,
                    block_index: 1,
                    offset: 0,
                    length: 2,
                },
                SelectionMarker {
                    id: 3,
                    block_index: 2,
                    offset: 5,
                    length: 0,
                },
            ],
            text_sections: vec![SelectionTextSection {
                index: 1,
                start_block: 1,
                end_block: 3,
            }],
            section_entry_counts: vec![2, 0],
        }
    }

    fn resolve(raw: &str) -> Result<ResolvedSelection, SelectionError> {
        let selection = parse_range_exact(raw).unwrap_or_else(|| panic!("parse {raw}"));
        resolve_range(&context(), &selection)
    }

    fn segments(raw: &str) -> Vec<(usize, usize, usize)> {
        resolve(raw)
            .unwrap_or_else(|e| panic!("{raw}: {e:?}"))
            .segments
            .into_iter()
            .map(|s| (s.block, s.start, s.end))
            .collect()
    }

    fn error_code(raw: &str) -> &'static str {
        resolve(raw).expect_err(raw).code
    }

    #[test]
    fn resolves_spans_and_edges() {
        assert_eq!(
            segments("@range:char:0:3-char:2:4"),
            vec![(0, 3, 9), (1, 0, 9), (2, 0, 4)]
        );
        assert_eq!(
            segments("@range:marker:1.end-block:2.start"),
            vec![(0, 6, 9), (1, 0, 9)]
        );
        assert_eq!(
            segments("@range:marker:1.start-marker:1.end"),
            vec![(0, 3, 6)]
        );
        assert_eq!(
            segments("@range:block:0"),
            vec![(0, 0, 9)]
        );
    }

    #[test]
    fn resolves_lines_sections_quotes() {
        assert_eq!(segments("@range:line:1:1"), vec![(1, 5, 9)]);
        assert_eq!(error_code("@range:line:1:2"), CHAM014);
        assert_eq!(
            segments("@range:section:1"),
            vec![(1, 0, 9), (2, 0, 9)]
        );
        assert_eq!(error_code("@range:section:9"), CHAM014);
        assert_eq!(segments("@range:quote:[己庚]"), vec![(1, 3, 5)]);
        assert_eq!(segments("@range:quote:1:[第二]"), vec![(1, 0, 2)]);
        assert_eq!(error_code("@range:quote:[不存在]"), CHAM014);
    }

    #[test]
    fn resolves_piece_title_and_notes() {
        assert_eq!(
            segments("@range:piece"),
            vec![(0, 0, 9), (1, 0, 9), (2, 0, 9), (3, 0, 8)]
        );
        assert_eq!(resolve("@range:title").unwrap().space, SelectionSpace::Title);
        assert_eq!(resolve("@range:note:0:1").unwrap().space, SelectionSpace::Notes);
        assert_eq!(error_code("@range:note:1:0"), CHAM014);
        assert_eq!(error_code("@range:note:0:2"), CHAM014);
    }

    #[test]
    fn rejects_invalid_geometry_and_spaces() {
        assert_eq!(error_code("@range:block:3-block:1"), CHAM015);
        assert_eq!(error_code("@range:char:0:2-char:0:2"), CHAM015);
        assert_eq!(error_code("@range:char:0:2"), CHAM015);
        assert_eq!(error_code("@range:block:0-title"), CHAM016);
        assert_eq!(error_code("@range:title-title"), CHAM016);
        assert_eq!(error_code("@range:block:9"), CHAM014);
        assert_eq!(error_code("@range:char:0:99"), CHAM014);
        assert_eq!(error_code("@range:marker:9"), CHAM014);
        assert_eq!(error_code("@range:marker:3"), CHAM015);
        assert_eq!(error_code("@range:x-page:1"), CHAM013);
    }

    #[test]
    fn rejects_surrogate_offsets_and_ambiguous_quotes() {
        let mut surrogate = context();
        surrogate.blocks = vec![SelectionBlock {
            text: "甲𠀀乙".to_string(),
            display: "甲𠀀乙".to_string(),
        }];
        let selection = parse_range_exact("@range:char:0:2-char:0:4").unwrap();
        assert_eq!(resolve_range(&surrogate, &selection).unwrap_err().code, CHAM014);
        let selection = parse_range_exact("@range:char:0:0-char:0:4").unwrap();
        assert_eq!(
            resolve_range(&surrogate, &selection).unwrap().segments,
            vec![SelectionSegment {
                block: 0,
                start: 0,
                end: 4
            }]
        );

        let mut repeated = context();
        repeated.blocks = vec![
            SelectionBlock {
                text: "甲乙".to_string(),
                display: "甲乙".to_string(),
            },
            SelectionBlock {
                text: "甲乙".to_string(),
                display: "甲乙".to_string(),
            },
        ];
        let selection = parse_range_exact("@range:quote:[甲]").unwrap();
        assert_eq!(
            resolve_range(&repeated, &selection).unwrap_err().code,
            CHAM014
        );
        let selection = parse_range_exact("@range:quote:1:[甲]").unwrap();
        assert_eq!(
            resolve_range(&repeated, &selection).unwrap().segments,
            vec![SelectionSegment {
                block: 1,
                start: 0,
                end: 1
            }]
        );
    }
}
