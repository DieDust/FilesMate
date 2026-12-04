use super::{Failed, check_cancel};
use fm_contracts::Cancel;
use lopdf::{Dictionary, Document, Object, ObjectId, content::Content};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy)]
struct Matrix(f32, f32, f32, f32);

impl Matrix {
    const IDENTITY: Self = Self(1., 0., 0., 1.);

    fn from_pdf(values: &[Object]) -> Option<Self> {
        let [a, b, c, d, _, _] = values else {
            return None;
        };
        Some(Self(
            a.as_float().ok()?,
            b.as_float().ok()?,
            c.as_float().ok()?,
            d.as_float().ok()?,
        ))
    }

    fn concat(self, Self(a, b, c, d): Self) -> Self {
        let Self(m, n, p, q) = self;
        Self(m * a + p * b, n * a + q * b, m * c + p * d, n * c + q * d)
    }

    fn edge(self) -> f32 {
        self.0.hypot(self.1).max(self.2.hypot(self.3))
    }
}

pub(super) fn image_edges(
    document: &Document,
    ppi: f32,
    cancel: &Cancel,
) -> Result<HashMap<ObjectId, u32>, Failed> {
    let mut scanner = Scanner {
        document,
        cancel,
        path: HashSet::new(),
        edges: HashMap::new(),
        pixels_per_unit: ppi / 72.,
        remaining_ops: 1_500_000,
    };
    for page in document.get_pages().values().copied() {
        check_cancel(cancel)?;
        if scanner.remaining_ops == 0 {
            break;
        }
        let Ok((direct, inherited)) = document.get_page_resources(page) else {
            continue;
        };
        let Some(resources) = direct.or_else(|| {
            inherited
                .first()
                .and_then(|id| document.get_dictionary(*id).ok())
        }) else {
            continue;
        };
        let unit = document
            .get_dictionary(page)
            .ok()
            .and_then(|dict| dict.get_deref(b"UserUnit", document).ok()?.as_float().ok())
            .filter(|value| value.is_finite() && *value > 0.)
            .unwrap_or(1.);
        let Ok(data) = document.get_page_content_with_limit(page, 2 * 1024 * 1024) else {
            continue;
        };
        scanner.scan(&data, resources, Matrix(unit, 0., 0., unit), 0)?;
    }
    Ok(scanner.edges)
}

struct Scanner<'a> {
    document: &'a Document,
    cancel: &'a Cancel,
    path: HashSet<ObjectId>,
    edges: HashMap<ObjectId, u32>,
    pixels_per_unit: f32,
    remaining_ops: usize,
}

impl Scanner<'_> {
    fn scan(
        &mut self,
        data: &[u8],
        resources: &Dictionary,
        mut matrix: Matrix,
        depth: usize,
    ) -> Result<(), Failed> {
        if depth > 8 || self.remaining_ops == 0 {
            return Ok(());
        }
        let document = self.document;
        let Ok(content) = Content::decode(data) else {
            return Ok(());
        };
        let Some(objects) = resources
            .get_deref(b"XObject", document)
            .ok()
            .and_then(|object| object.as_dict().ok())
        else {
            return Ok(());
        };
        let mut stack = Vec::new();
        for operation in content.operations.into_iter().take(self.remaining_ops) {
            if self.remaining_ops == 0 {
                break;
            }
            self.remaining_ops -= 1;
            match operation.operator.as_str() {
                "q" => stack.push(matrix),
                "Q" => matrix = stack.pop().unwrap_or(Matrix::IDENTITY),
                "cm" => {
                    if let Some(transform) = Matrix::from_pdf(&operation.operands) {
                        matrix = matrix.concat(transform);
                    }
                }
                "Do" => {
                    check_cancel(self.cancel)?;
                    let Some(operand) = operation.operands.first().and_then(|o| o.as_name().ok())
                    else {
                        continue;
                    };
                    let Some((Some(id), stream)) = objects
                        .get(operand)
                        .ok()
                        .and_then(|o| document.dereference(o).ok())
                        .and_then(|(id, o)| Some((id, o.as_stream().ok()?)))
                    else {
                        continue;
                    };
                    match stream
                        .dict
                        .get_deref(b"Subtype", document)
                        .ok()
                        .and_then(|o| o.as_name().ok())
                    {
                        Some(b"Image") => {
                            let edge = matrix.edge() * self.pixels_per_unit;
                            if edge.is_finite() && edge >= 1. {
                                let edge = edge.ceil().max(24.) as u32;
                                self.edges
                                    .entry(id)
                                    .and_modify(|old| *old = (*old).max(edge))
                                    .or_insert(edge);
                            }
                        }
                        Some(b"Form") if self.path.insert(id) => {
                            let child_resources = stream
                                .dict
                                .get_deref(b"Resources", document)
                                .ok()
                                .and_then(|o| o.as_dict().ok())
                                .unwrap_or(resources);
                            let form_matrix = stream
                                .dict
                                .get_deref(b"Matrix", document)
                                .ok()
                                .and_then(|o| o.as_array().ok())
                                .and_then(|values| Matrix::from_pdf(values))
                                .unwrap_or(Matrix::IDENTITY);
                            let bytes = if stream.dict.has(b"Filter") {
                                stream.decompressed_content_with_limit(512 * 1024).ok()
                            } else {
                                (stream.content.len() <= 512 * 1024).then(|| stream.content.clone())
                            };
                            if let Some(bytes) = bytes {
                                self.scan(
                                    &bytes,
                                    child_resources,
                                    matrix.concat(form_matrix),
                                    depth + 1,
                                )?;
                            }
                            self.path.remove(&id);
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}
