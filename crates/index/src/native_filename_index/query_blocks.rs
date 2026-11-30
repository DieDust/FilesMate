//! Stream verified candidates from a compact live index.
use super::{
    Node, PostingLayout, Result,
    postings::{BLOCK_SIZE, decode},
};
use rusqlite::{Connection, Row, Rows, Statement, ToSql, params, params_from_iter};
use std::{borrow::Cow, fmt::Write as _, io, iter, sync::OnceLock};

const NODE_BATCH: usize = 64;
const PREFIX_BLOCKS: &str = "SELECT bucket, ids FROM gram_blocks
    WHERE gram BETWEEN ?1 AND ?2 ORDER BY gram, bucket";

fn bucket_base(bucket: i64) -> io::Result<i64> {
    bucket.checked_mul(BLOCK_SIZE as i64).filter(|&base| base >= 0)
        .ok_or_else(|| invalid("Invalid filename index posting bucket"))
}

pub(super) fn visit_pending(
    db: &Connection, folded: &str, mut accept: impl FnMut(Node) -> Result<bool>,
) -> Result<bool> {
    if !super::postings::delta::exists(db)? {
        return Ok(true);
    }
    let mut statement = db.prepare(
        "SELECT n.id,n.parent,n.name,n.attributes FROM live_posting_delta AS d
         CROSS JOIN nodes AS n ON n.id=d.node WHERE instr(d.added,?1)>0 ORDER BY d.node",
    )?;
    let mut rows = statement.query([folded])?;
    while let Some(row) = rows.next()? {
        if !accept(decode_node(row, PostingLayout::Compact)?)? {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(super) fn visit(
    db: &Connection,
    folded: &str,
    prefix_range: Option<(i64, i64)>,
    ranked_grams: &[(u64, i64)],
    layout: PostingLayout,
    mut accept: impl FnMut(Node) -> Result<bool>,
) -> Result<()> {
    let (mut blocks, terms, gram_columns, batch_size) = if let Some((low, high)) = prefix_range {
        (db.prepare(PREFIX_BLOCKS)?, vec![low, high], 1, NODE_BATCH)
    } else if !ranked_grams.is_empty() {
        let columns = ranked_grams.len();
        let terms = ranked_grams
            .iter()
            .map(|&(_, gram)| gram)
            .collect::<Vec<_>>();
        let batch_size = ranked_grams[0].0.clamp(1, NODE_BATCH as u64) as usize;
        (
            db.prepare(&intersection_sql(columns)?)?,
            terms,
            columns,
            batch_size,
        )
    } else {
        return Ok(());
    };
    let mut rows = blocks.query(params_from_iter(terms))?;
    let mut verify = db.prepare(&verification_sql(batch_size, layout))?;
    let mut pending = Vec::with_capacity(batch_size);

    // The caller's SQLite progress handler runs during both block iteration
    // and node verification. Work between those steps is limited to a block.
    while let Some(row) = rows.next()? {
        let base = bucket_base(row.get(0)?)?;
        let mut candidates = offsets(row, 1, base)?;
        for column in 2..=gram_columns {
            if candidates.is_empty() {
                break;
            }
            intersect(&mut candidates, &offsets(row, column, base)?);
        }
        for offset in candidates {
            let id = base
                .checked_add(i64::from(offset))
                .ok_or_else(|| invalid("Filename index posting ID is out of range"))?;
            pending.push(id);
            if pending.len() == batch_size {
                if !visit_nodes(
                    &mut verify,
                    folded,
                    &pending,
                    prefix_range.is_some(),
                    layout,
                    &mut accept,
                )? {
                    return Ok(());
                }
                pending.clear();
            }
        }
    }
    if !pending.is_empty() {
        visit_nodes(
            &mut verify,
            folded,
            &pending,
            prefix_range.is_some(),
            layout,
            &mut accept,
        )?;
    }
    Ok(())
}

fn intersection_sql(grams: usize) -> Result<String> {
    let mut sql = String::from("SELECT b0.bucket, b0.ids");
    for index in 1..grams {
        write!(sql, ", b{index}.ids")?;
    }
    sql.push_str(" FROM gram_blocks AS b0");
    // Ranked from fewest hits so the first cursor visits the selective list.
    for index in 1..grams {
        write!(
            sql,
            " CROSS JOIN gram_blocks AS b{index} ON b{index}.bucket = b0.bucket AND b{index}.gram = ?{}",
            index + 1
        )?;
    }
    sql.push_str(" WHERE b0.gram = ?1 ORDER BY b0.bucket");
    Ok(sql)
}

fn offsets(row: &Row<'_>, column: usize, base: i64) -> Result<Vec<u16>> {
    let offsets = decode(row.get_ref(column)?.as_blob()?)?;
    if base == 0 && offsets.first() == Some(&0) {
        return Err(invalid("Invalid zero filename index posting ID").into());
    }
    Ok(offsets)
}

fn intersect(candidates: &mut Vec<u16>, other: &[u16]) {
    // Stay with point lookups when one list is sparse and the other dense.
    if candidates.len() < other.len() / 8 {
        candidates.retain(|value| other.binary_search(value).is_ok());
        return;
    }
    let mut cursor = 0;
    candidates.retain(|candidate| {
        while other.get(cursor).is_some_and(|value| value < candidate) {
            cursor += 1;
        }
        other.get(cursor) == Some(candidate)
    });
}

fn verification_sql(batch_size: usize, layout: PostingLayout) -> Cow<'static, str> {
    static FULL_BATCH: OnceLock<String> = OnceLock::new();
    static COMPACT_BATCH: OnceLock<String> = OnceLock::new();
    if batch_size == NODE_BATCH {
        let sql = if layout.compact_names() { &COMPACT_BATCH } else { &FULL_BATCH };
        Cow::Borrowed(sql.get_or_init(|| node_sql(NODE_BATCH, layout)))
    } else {
        Cow::Owned(node_sql(batch_size, layout))
    }
}

fn node_sql(batch_size: usize, layout: PostingLayout) -> String {
    let ids = vec!["?"; batch_size].join(",");
    let name = layout.search_text();
    format!(
        "SELECT id, parent, name, attributes FROM nodes
         WHERE instr({name}, ?1) > 0 AND id IN ({ids}) ORDER BY id"
    )
}

fn visit_nodes(
    verify: &mut Statement<'_>,
    folded: &str,
    ids: &[i64],
    prefix_order: bool,
    layout: PostingLayout,
    accept: &mut impl FnMut(Node) -> Result<bool>,
) -> Result<bool> {
    let padding = verify.parameter_count() - 1 - ids.len();
    let null = None::<i64>;
    let args = iter::once(&folded as &dyn ToSql)
        .chain(ids.iter().map(|id| id as &dyn ToSql))
        .chain(iter::repeat_n(&null as &dyn ToSql, padding));
    let mut rows = verify.query(params_from_iter(args))?;
    if prefix_order {
        // An IN query emits ID order. A prefix batch can span several grams,
        // so dispatch in the original order and retain repeats for the caller.
        let mut verified = Vec::with_capacity(ids.len());
        while let Some(row) = rows.next()? {
            verified.push(decode_node(row, layout)?);
        }
        for &id in ids {
            let Ok(position) = verified.binary_search_by_key(&(id as u64), |node| node.id) else {
                continue;
            };
            let node = &verified[position];
            if !accept(Node {
                name: node.name.clone(),
                ..*node
            })? {
                return Ok(false);
            }
        }
    } else {
        while let Some(row) = rows.next()? {
            if !accept(decode_node(row, layout)?)? {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

fn decode_node(row: &Row<'_>, layout: PostingLayout) -> Result<Node> {
    Ok(Node {
        id: row.get::<_, i64>(0)? as u64,
        parent: row.get::<_, i64>(1)? as u64,
        name: layout.filename(row.get_ref(2)?.as_blob()?)?,
        attributes: row.get(3)?,
    })
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
