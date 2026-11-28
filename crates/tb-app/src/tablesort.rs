//! Sorting and steadier ordering for the first table of a widget view (review: processes
//! can't be sorted and reshuffle every second). Works on any table, so plugin tables get
//! clickable sort headers for free.

use std::time::{Duration, Instant};

use tb_plugin::ViewNode;
use tb_plugin::view::Cell;

/// Rows are re-ranked at most this often; between re-ranks the values update in place.
pub const RERANK: Duration = Duration::from_secs(3);

/// Sort column and direction (`true` = descending).
pub type Sort = (usize, bool);

fn text(c: &Cell) -> &str {
    match c {
        Cell::Plain(t) => t,
        Cell::Toned { text, .. } => text,
    }
}

/// `13%` → 13, `511M` → 511·2²⁰, `–` → -1; None when the text is not a number.
fn number(s: &str) -> Option<f64> {
    let s = s.trim();
    if s == "–" || s == "-" {
        return Some(-1.0);
    }
    let end = s.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(s.len());
    let v: f64 = s[..end].parse().ok()?;
    let mult = match s[end..].trim().chars().next() {
        Some('K') | Some('k') => 1024.0,
        Some('M') => 1024.0 * 1024.0,
        Some('G') => 1024.0 * 1024.0 * 1024.0,
        Some('T') => 1024.0_f64.powi(4),
        _ => 1.0,
    };
    Some(v * mult)
}

fn cmp_cells(a: &Cell, b: &Cell) -> std::cmp::Ordering {
    match (number(text(a)), number(text(b))) {
        (Some(x), Some(y)) => x.total_cmp(&y),
        _ => text(a).to_lowercase().cmp(&text(b).to_lowercase()),
    }
}

fn first_table(v: &mut ViewNode) -> Option<(&mut Vec<String>, &mut Vec<Vec<Cell>>)> {
    match v {
        ViewNode::Table { columns, rows, .. } => Some((columns, rows)),
        ViewNode::Col { children, .. } | ViewNode::Row { children, .. } => children.iter_mut().find_map(first_table),
        _ => None,
    }
}

/// The direction a column starts in when first clicked: names ascending, numbers descending.
pub fn first_direction(view: &ViewNode, col: usize) -> bool {
    let mut v = view.clone();
    first_table(&mut v)
        .and_then(|(_, rows)| rows.first().and_then(|r| r.get(col)).map(|c| number(text(c)).is_some()))
        .unwrap_or(false)
}

/// Apply `sort` (or `default`, if any) to the first table of `view`, keeping the previous
/// row order between re-ranks. `order` holds the row keys of the last ranking.
pub fn arrange(
    view: &mut ViewNode,
    sort: Option<Sort>,
    default: Option<Sort>,
    order: &mut Vec<String>,
    ranked_at: &mut Option<Instant>,
    now: Instant,
) {
    let active = sort.or(default);
    let Some((columns, rows)) = first_table(view) else { return };
    let Some((col, desc)) = active else { return };
    if col >= columns.len() {
        return;
    }
    // Rows are identified by their name and, when there is one, their pid column.
    let pid = columns.iter().position(|c| c == "pid");
    let key = |r: &Vec<Cell>| {
        format!("{}|{}", r.first().map(text).unwrap_or(""), pid.and_then(|p| r.get(p)).map(text).unwrap_or(""))
    };
    let stale = ranked_at.is_none_or(|t| now.duration_since(t) >= RERANK);
    if stale {
        let mut idx: Vec<usize> = (0..rows.len()).collect();
        idx.sort_by(|&a, &b| {
            let o = match (rows[a].get(col), rows[b].get(col)) {
                (Some(x), Some(y)) => cmp_cells(x, y),
                _ => std::cmp::Ordering::Equal,
            };
            if desc { o.reverse() } else { o }
        });
        *order = idx.iter().map(|&i| key(&rows[i])).collect();
        *ranked_at = Some(now);
    }
    let pos = |r: &Vec<Cell>| order.iter().position(|k| *k == key(r)).unwrap_or(usize::MAX);
    rows.sort_by_key(pos); // stable: new rows keep their relative order at the end
    columns[col] = format!("{} {}", columns[col], if desc { "▾" } else { "▴" });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(rows: &[(&str, &str)]) -> ViewNode {
        ViewNode::Table {
            columns: vec!["process".into(), "cpu".into()],
            rows: rows.iter().map(|(a, b)| vec![Cell::Plain(a.to_string()), Cell::Plain(b.to_string())]).collect(),
            actions: None,
        }
    }

    fn names(v: &mut ViewNode) -> Vec<String> {
        first_table(v).unwrap().1.iter().map(|r| text(&r[0]).to_string()).collect()
    }

    #[test]
    fn sorts_numbers_with_units_and_marks_the_column() {
        let mut v = table(&[("a", "5M"), ("b", "263M"), ("c", "1G"), ("d", "–")]);
        let (mut o, mut at) = (vec![], None);
        arrange(&mut v, Some((1, true)), None, &mut o, &mut at, Instant::now());
        assert_eq!(names(&mut v), ["c", "b", "a", "d"]);
        assert_eq!(first_table(&mut v).unwrap().0[1], "cpu ▾");
    }

    #[test]
    fn order_holds_between_reranks_while_values_change() {
        let t0 = Instant::now();
        let (mut o, mut at) = (vec![], None);
        let mut v = table(&[("a", "10%"), ("b", "9%")]);
        arrange(&mut v, None, Some((1, true)), &mut o, &mut at, t0);
        assert_eq!(names(&mut v), ["a", "b"]);
        // b overtakes a one second later: the order stays, the values would update.
        let mut v = table(&[("a", "9%"), ("b", "10%")]);
        arrange(&mut v, None, Some((1, true)), &mut o, &mut at, t0 + Duration::from_secs(1));
        assert_eq!(names(&mut v), ["a", "b"]);
        let mut v = table(&[("a", "9%"), ("b", "10%")]);
        arrange(&mut v, None, Some((1, true)), &mut o, &mut at, t0 + Duration::from_secs(4));
        assert_eq!(names(&mut v), ["b", "a"]);
    }
}
