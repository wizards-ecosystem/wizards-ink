use super::*;

use crate::interp::heap::{counters, reset_counters, stop_counters};

#[test]
fn a_slice_shares_storage_and_reports_what_it_retains() {
    let bytes = WzBytes::new((0..=255).collect());
    reset_counters();
    let slice = bytes.slice(10, 12);
    let seen = counters();
    stop_counters();
    assert_eq!(slice.as_slice(), [10, 11]);
    assert_eq!(slice.storage_count(), 2);
    assert_eq!((seen.byte_slices, seen.byte_slice_retained), (1, 254));
    assert_eq!((seen.cow_clones, seen.allocations), (0, 0));
}

#[test]
fn a_write_to_shared_storage_copies_only_the_window() {
    let original = WzBytes::new(vec![0; 1024]);
    let mut window = original.slice(100, 104);
    reset_counters();
    window.as_mut_slice()[0] = 9;
    let seen = counters();
    stop_counters();
    assert_eq!(window.as_slice(), [9, 0, 0, 0]);
    assert_eq!(original.as_slice()[100], 0);
    assert_eq!((seen.cow_clones, seen.bytes_copied), (1, 4));
    assert_eq!(window.storage_count(), 1);
}

#[test]
fn a_write_to_unique_storage_copies_nothing() {
    let mut bytes = WzBytes::new(vec![1, 2, 3]);
    reset_counters();
    bytes.as_mut_slice()[1] = 7;
    bytes.extend(&[4]);
    let seen = counters();
    stop_counters();
    assert_eq!(bytes.as_slice(), [1, 7, 3, 4]);
    assert_eq!((seen.cow_clones, seen.bytes_copied), (0, 0));
}

#[test]
fn growing_a_unique_window_drops_the_bytes_outside_it() {
    let mut bytes = WzBytes::new(vec![1, 2, 3, 4, 5]).slice(1, 3);
    bytes.extend(&[9]);
    assert_eq!(bytes.as_slice(), [2, 3, 9]);
    assert_eq!(bytes.storage.len(), 3);
    bytes.replace_range(0..1, &[7, 7]);
    assert_eq!(bytes.as_slice(), [7, 7, 3, 9]);
}

#[test]
fn equality_order_and_show_read_only_the_window() {
    let whole = WzBytes::new(vec![0x01, 0xff, 0x7a, 0x00]);
    let window = whole.slice(0, 3);
    assert_eq!(window, WzBytes::new(vec![0x01, 0xff, 0x7a]));
    assert!(window < whole);
    assert_eq!(window.to_string(), "Bytes[01 ff 7a]");
    assert_eq!(WzBytes::new(Vec::new()).to_string(), "Bytes[]");
}
