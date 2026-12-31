use sra_krx::{market::Costs, pnl::{self, Exit}};
use std::path::Path;

/// `blotter.sqlite` holds invented trades: a stop, a practice trade, a merger booked as a sale, an
/// open position and 60 bot-closed trades. Its 512-byte pages force deep trees and overflow pages.
#[test]
fn rebuilds_trades_from_the_database() {
    let b = pnl::read_blotter(Path::new("tests/fixtures/blotter.sqlite")).unwrap();
    assert_eq!(b.practice, vec![("000020".to_string(), 10)]);
    assert_eq!(b.recorded, -1.5);
    let found = pnl::find_merges(&b.fills);
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].1.code.as_str(), found[0].1.from, found[0].1.to), ("000030", 500, 100));
    let fills: Vec<_> = b.fills.iter().enumerate().filter(|x| x.0 != found[0].0).map(|x| x.1.clone()).collect();
    let book = pnl::build(&fills, &[found[0].1.clone()], &Costs::Y2026);
    assert_eq!(book.trades.len(), 62);
    let t = |c: &str| book.trades.iter().find(|t| t.code == c).unwrap();
    assert_eq!(t("000010").exit, Exit::Stop);
    assert!((t("000010").net() - (-4100.0 - 15.0 - 95900.0 * 0.00215)).abs() < 1e-6);
    assert!((t("000030").gross + 40000.0).abs() < 1e-6);
    assert!(book.trades.iter().filter(|t| t.code == "000050").all(|t| t.exit == Exit::Bot));
    let held: Vec<_> = book.open.iter().map(|l| (l.code.clone(), l.qty)).collect();
    assert_eq!(held, b.positions.into_iter().collect::<Vec<_>>());
    assert!(book.unmatched.is_empty());
}
