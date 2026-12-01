use plainbase_objectstore::{MirrorListedEntry, pack_for_fetch};

fn assert_packing(name: &str) {
    let cases = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/fetch-packing/cases.tsv"
    ));
    assert_eq!(cases.lines().count(), 10);
    let (_, row) = cases
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .find(|(label, _)| *label == name)
        .unwrap();
    let [budget, count_cap, sizes, expected]: [&str; 4] =
        row.split('\t').collect::<Vec<_>>().try_into().unwrap();
    let sizes = if sizes == "-" {
        Vec::new()
    } else if let Some(count) = sizes.strip_prefix("?*") {
        vec![None; count.parse().unwrap()]
    } else {
        sizes
            .split(',')
            .map(|size| (size != "?").then(|| size.parse::<i64>().unwrap()))
            .collect()
    };
    let entries: Vec<_> = sizes
        .into_iter()
        .enumerate()
        .map(|(i, size)| {
            (
                format!("k{i}"),
                MirrorListedEntry {
                    raw_relative: format!("k{i}.md"),
                    etag: format!("\"e{i}\""),
                    declared_size: size,
                },
            )
        })
        .collect();
    let chunks = pack_for_fetch(
        entries.clone(),
        budget.parse().unwrap(),
        count_cap.parse().unwrap(),
    );
    let chunk_sizes = if expected == "-" {
        Vec::new()
    } else {
        expected
            .split(',')
            .map(|size| size.parse::<usize>().unwrap())
            .collect()
    };
    assert_eq!(chunks.iter().map(Vec::len).collect::<Vec<_>>(), chunk_sizes);
    assert_eq!(chunks.into_iter().flatten().collect::<Vec<_>>(), entries);
}

#[test]
fn entries_under_the_byte_budget_pack_into_one_chunk_order_preserved() {
    assert_packing("under_budget");
}

#[test]
fn a_chunk_closes_when_the_next_entry_would_exceed_the_byte_budget() {
    assert_packing("close_by_bytes");
}

#[test]
fn a_single_entry_larger_than_the_budget_still_gets_a_chunk_alone() {
    assert_packing("oversized");
}

#[test]
fn an_unknown_declared_size_counts_as_a_1_64_budget_share_bounding_unknowns_per_chunk_without_solo_packing_them()
 {
    // Charging the full budget would put every unknown in its own chunk. With a share of
    // 6400 / 64 = 100, the chunk has 50 + 100 + 50 = 200 bytes and all three entries fit.
    assert_packing("mixed_unknown");
}

#[test]
fn unknown_sizes_close_a_chunk_at_64_entries_even_when_the_count_cap_is_higher() {
    assert_packing("unknown_threshold");
}

#[test]
fn the_count_cap_closes_a_chunk_even_when_bytes_remain() {
    assert_packing("close_by_count");
}

#[test]
fn a_long_max_value_declared_size_cannot_overflow_the_budget_sum_and_void_the_bound() {
    // Adding the next 300 bytes to the maximum signed size would wrap a naive sum negative.
    // That sum would look under budget and keep the oversized entry in the chunk.
    assert_packing("maximum_size");
}

#[test]
fn an_all_null_listing_still_packs_multiple_entries_per_chunk_the_count_cap_can_close_first() {
    assert_packing("unknown_count_cap");
}

#[test]
fn no_entry_is_lost_or_duplicated_across_any_packing() {
    assert_packing("no_lost_entries");
}

#[test]
fn empty_input_packs_to_no_chunks() {
    assert_packing("empty");
}
