//! The remote pointer as the local cursor. RDP and VNC servers send the
//! pointer's picture; drawn into the remote screen it lags behind the mouse
//! (a round trip and a frame), so, as MyRemote's IronRDP sets it as the
//! page's cursor, it becomes this machine's cursor. The window toolkit has
//! only the standard cursors, so the picture is told apart by its shape.

/// The remote pointer's kind, as a standard cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PointerShape {
    #[default]
    Arrow,
    IBeam,
    Hand,
    ResizeLeftRight,
    ResizeUpDown,
    /// ↖↘
    ResizeNwse,
    /// ↗↙
    ResizeNesw,
    Move,
    Crosshair,
    NotAllowed,
    /// The remote hides its pointer (typing, a video).
    Hidden,
}

/// The kind of a pointer picture of `width` x `height` pixels, given
/// whether a pixel is painted (soft shadows left out). Told apart by shape
/// alone: servers do not always put the hotspot where the picture points
/// (xrdp's is a few pixels off).
pub fn classify(width: usize, height: usize, painted: impl Fn(usize, usize) -> bool) -> PointerShape {
    let mut on = vec![false; width * height];
    let (mut x0, mut y0, mut x1, mut y1, mut n) = (usize::MAX, usize::MAX, 0, 0, 0usize);
    for y in 0..height {
        for x in 0..width {
            if painted(x, y) {
                on[y * width + x] = true;
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
                n += 1;
            }
        }
    }
    if n == 0 {
        return PointerShape::Hidden;
    }
    let (bw, bh) = ((x1 - x0 + 1) as f32, (y1 - y0 + 1) as f32);
    let (cx, cy) = (x0 as f32 + bw / 2., y0 as f32 + bh / 2.);
    let at = |x: usize, y: usize| on[y * width + x];
    // Painted pixels of a row or a column of the box.
    let row = |y: usize| (x0..=x1).filter(|&x| at(x, y)).count();
    let col = |x: usize| (y0..=y1).filter(|&y| at(x, y)).count();
    let thin = |count: usize, across: f32| count as f32 <= (across * 0.35).max(3.);

    // An arrow: its tip in the top left corner, a long left edge.
    let tip = (x0..=x1).find(|&x| at(x, y0)).unwrap_or(x0);
    if row(y0) <= 2 && tip <= x0 + 1 && col(x0) as f32 >= bh * 0.6 {
        return PointerShape::Arrow;
    }
    // A hand: one finger up, left of the middle, over a wide palm.
    let top = y0..=(y0 + (bh / 4.) as usize).min(y1);
    let finger: Vec<usize> = top.clone().flat_map(|y| (x0..=x1).filter(move |&x| at(x, y))).collect();
    if top.clone().all(|y| row(y) as f32 <= bw * 0.4) && !finger.is_empty() {
        let mid = finger.iter().sum::<usize>() as f32 / finger.len() as f32 + 0.5;
        if (mid - x0 as f32) / bw < 0.42 && (y0..=y1).any(|y| row(y) as f32 >= bw * 0.7) {
            return PointerShape::Hand;
        }
    }
    // Bars along the box's sides: an I-beam's serifs, the edge a resize
    // arrow points to, or the corner of a corner resize.
    let wide = |y: usize| row(y) as f32 >= bw * 0.75;
    let tall = |x: usize| col(x) as f32 >= bh * 0.75;
    let near = |a: usize, b: usize| a.abs_diff(b) <= 2;
    let bar_top = (y0..=y1).any(|y| near(y, y0) && wide(y));
    let bar_bottom = (y0..=y1).any(|y| near(y, y1) && wide(y));
    let bar_left = (x0..=x1).any(|x| near(x, x0) && tall(x));
    let bar_right = (x0..=x1).any(|x| near(x, x1) && tall(x));
    let mid_row = row((y0 + y1) / 2);
    let mid_col = col((x0 + x1) / 2);
    if bar_top && bar_bottom && !bar_left && !bar_right && thin(mid_row, bw) {
        return PointerShape::IBeam;
    }
    match (bar_top, bar_bottom, bar_left, bar_right) {
        (false, true, false, true) | (true, false, true, false) => return PointerShape::ResizeNwse,
        (false, true, true, false) | (true, false, false, true) => return PointerShape::ResizeNesw,
        (true, false, false, false) | (false, true, false, false) => return PointerShape::ResizeUpDown,
        (false, false, true, false) | (false, false, false, true) => return PointerShape::ResizeLeftRight,
        _ => {}
    }
    // Double arrows: long with a thin middle.
    if bh >= bw * 1.2 && thin(mid_row, bw) {
        return PointerShape::ResizeUpDown;
    }
    if bw >= bh * 1.2 && thin(mid_col, bh) {
        return PointerShape::ResizeLeftRight;
    }
    // Square: a cross (thin, or with arrowheads), a diagonal arrow or a
    // ring with a slash.
    let near_mid = (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .filter(|&(x, y)| at(x, y) && ((x as f32 - cx + 0.5).abs() <= 2. || (y as f32 - cy + 0.5).abs() <= 2.))
        .count();
    if near_mid as f32 >= n as f32 * 0.8 {
        // Arrowheads: rows or columns away from the middle lines wider than a line.
        let rows = (y0..=y1).filter(|&y| (y as f32 - cy + 0.5).abs() > 2.).map(row).max().unwrap_or(0);
        let cols = (x0..=x1).filter(|&x| (x as f32 - cx + 0.5).abs() > 2.).map(col).max().unwrap_or(0);
        return if rows.max(cols) >= 3 { PointerShape::Move } else { PointerShape::Crosshair };
    }
    let along = |anti: bool| {
        (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let (u, v) = ((x as f32 - x0 as f32) / bw, (y as f32 - y0 as f32) / bh);
                at(x, y) && (if anti { (u + v - 1.).abs() } else { (u - v).abs() }) <= 0.35
            })
            .count()
    };
    if along(false) as f32 >= n as f32 * 0.85 {
        return PointerShape::ResizeNwse;
    }
    if along(true) as f32 >= n as f32 * 0.85 {
        return PointerShape::ResizeNesw;
    }
    // A ring: its corners are empty, the middle of each side painted.
    let side = |x: usize, y: usize| (x.saturating_sub(1)..=(x + 1).min(width - 1)).any(|x| (y.saturating_sub(1)..=(y + 1).min(height - 1)).any(|y| at(x, y)));
    let (mx, my) = ((x0 + x1) / 2, (y0 + y1) / 2);
    if side(mx, y0) && side(mx, y1) && side(x0, my) && side(x1, my) && !at(x0, y0) && !at(x1, y1) && !at(x1, y0) && !at(x0, y1) {
        return PointerShape::NotAllowed;
    }
    PointerShape::Arrow
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture from rows of text: '#' painted.
    fn shape(rows: &[&str], _hotspot: (usize, usize)) -> PointerShape {
        let w = rows.iter().map(|r| r.len()).max().unwrap();
        classify(w, rows.len(), |x, y| rows[y].as_bytes().get(x) == Some(&b'#'))
    }

    #[test]
    fn standard_pointers() {
        let arrow = ["#.......", "##......", "###.....", "####....", "#####...", "######..", "###.....", "#.##....", "..##...."];
        assert_eq!(shape(&arrow, (0, 0)), PointerShape::Arrow);

        let ibeam = ["###.###", "...#...", "...#...", "...#...", "...#...", "...#...", "...#...", "...#...", "...#...", "###.###"];
        assert_eq!(shape(&ibeam, (3, 5)), PointerShape::IBeam);

        let hand = ["..##......", "..##......", "..##......", "..######..", "..#######.", "#.########", "##########", ".#########", "..########", "...######."];
        assert_eq!(shape(&hand, (2, 0)), PointerShape::Hand);

        let horizontal = ["...#.........#...", "..##.........##..", ".###############.", "#################", ".###############.", "..##.........##..", "...#.........#..."];
        assert_eq!(shape(&horizontal, (8, 3)), PointerShape::ResizeLeftRight);

        let vertical: Vec<String> = (0..17).map(|y| {
            let w = match y { 0 | 16 => 1, 1 | 15 => 3, 2 | 14 => 5, 3 | 13 => 7, _ => 3 };
            let pad = (7 - w) / 2;
            format!("{}{}{}", ".".repeat(pad), "#".repeat(w), ".".repeat(7 - w - pad))
        }).collect();
        let vertical: Vec<&str> = vertical.iter().map(String::as_str).collect();
        assert_eq!(shape(&vertical, (3, 8)), PointerShape::ResizeUpDown);

        let cross = ["....#....", "....#....", "....#....", "....#....", "#########", "....#....", "....#....", "....#....", "....#...."];
        assert_eq!(shape(&cross, (4, 4)), PointerShape::Crosshair);

        let moving = ["....#....", "...###...", "..#####..", "....#....", "#########", "....#....", "..#####..", "...###...", "....#...."];
        assert_eq!(shape(&moving, (4, 4)), PointerShape::Move);

        let nwse = ["####.....", "###......", "##.#.....", "#...#....", "....#....", "....#...#", ".....#.##", "......###", ".....####"];
        assert_eq!(shape(&nwse, (4, 4)), PointerShape::ResizeNwse);

        let nesw: Vec<String> = nwse.iter().map(|r| r.chars().rev().collect()).collect();
        let nesw: Vec<&str> = nesw.iter().map(String::as_str).collect();
        assert_eq!(shape(&nesw, (4, 4)), PointerShape::ResizeNesw);

        let ring = ["...#####...", "..#.....#..", ".#.......#.", "#..#......#", "#...#.....#", "#....#....#", "#.....#...#", "#......#..#", ".#.......#.", "..#.....#..", "...#####..."];
        assert_eq!(shape(&ring, (5, 5)), PointerShape::NotAllowed);

        assert_eq!(shape(&["....", "...."], (0, 0)), PointerShape::Hidden);
    }

    /// Pointers xrdp sent from XFCE (Adwaita): '#' painted, '+' its soft
    /// shadow (left out).
    #[test]
    fn xrdp_pointers() {
        let cases: [(PointerShape, &[&str]); 7] = [
        // xrdp_ibeam_plain
        (PointerShape::IBeam, &["####.####", "#########", "#########", "...###...", "...###...", "...###...", "...###...", "...###...", "...###...", "...###...", "...###...", "...###...", "...###...", "...###...", "...###...", "#########", "#########", "####.####"]),
        // xrdp_arrow_plain
        (PointerShape::Arrow, &["#..........", "##.........", "###........", "####.......", "#####......", "######.....", "#######....", "########...", "#########..", "##########.", "###########", "#######....", "###.####...", "##..####...", "#....####..", ".....####..", "......####.", "......####.", ".......##.."]),
        // xrdp_ibeam
        (PointerShape::IBeam, &["++++++++++++.", "+#########++.", "+#########+++", "+#########+++", "++++####+++++", "++++###+++++.", ".+++###++++..", "..++###+++...", "..++###+++...", "..++###+++...", "..++###+++...", "..++###+++...", "..++###+++...", "..++###+++...", "..++###+++...", "..++###+++...", "..++###+++...", "++++###+++++.", "+#########++.", "+#########+++", "+#########+++", "+++++++++++++", "++++++++++++."]),
        // xrdp_right_side
        (PointerShape::ResizeLeftRight, &["................++++..", "........++++..+####++.", "........+#+++.+####+++", ".......++##++++####+++", ".......++###+++####+++", ".......++####++####+++", "..+++++++#####+####+++", ".+#################+++", "+##################+++", "+##################+++", "+##################+++", "+##################+++", "+++++++++##########+++", "+++++++++#####+####+++", "..+++++++####++####+++", ".......++###+++####+++", ".......++##++++####+++", ".......++++++++####+++", "........+++++.++++++++", "........++++..+++++++.", "...............+++++.."]),
        // xrdp_bottom_side
        (PointerShape::ResizeUpDown, &["........+++++........", "......++####++.......", "......+#####+++......", ".....++#####+++......", ".....++#####+++......", ".....++#####+++......", ".....++#####+++......", ".....++#####+++......", ".++++++#####+++++++..", ".+###############+++.", "+++##############+++.", ".+++############++++.", "..+++##########++++..", "...+++########++++...", "..+++++######++++++..", "+#################++.", "+#################+++", "+#################+++", "+#################+++", "++++############+++++", ".+++++++++++++++++++.", "..+++++++++++++++++.."]),
        // xrdp_bottom_right_corner
        (PointerShape::ResizeNwse, &["....+++...............", "..++#+++.....+++++++..", ".++###+++...+#+####++.", ".+#####+++.+##+####+++", "++######+++###+####+++", ".++######+####+####+++", ".+++##########+####+++", "..+++#########+####+++", "...+++########+####+++", "....++########+####+++", "....+#########+####+++", "...+##########+####+++", "..+###########+####+++", ".++++++++++++++####+++", ".+#################+++", ".+#################+++", "++#################+++", "++#################+++", ".+++++++++++++++++++++", ".++++++++++++++++++++.", "...+++++++++++++++++.."]),
        // xrdp_arrow
        (PointerShape::Arrow, &[".++.............", "++++............", "+#+++...........", "+##+++..........", "+###+++.........", "+####+++........", "+#####+++.......", "+######+++......", "+#######+++.....", "+########+++....", "+#########+++...", "+##########+++..", "+###########+++.", "+############+++", "+########+++++++", "+#########++++++", "+#########++++..", "+###+#####+++...", "+##+++#####++...", "++++++#####+++..", "++++.++####+++..", ".++..++####+++..", "......+++++++...", ".......+++++...."]),
        ];
        for (want, rows) in cases {
            assert_eq!(shape(rows, (0, 0)), want, "{}", rows.join("\n"));
        }
    }
}
