// Shared by the browser and CLI. Bound both edge length and surface memory.
pub fn parse(raw: &str) -> Option<(i32, i32)> {
    let (width, height) = raw.split_once(['x', 'X'])?;
    let edge = |s: &str| {
        s.bytes().all(|b| b.is_ascii_digit()).then_some(())?;
        s.parse::<i32>().ok().filter(|n| (1..=8192).contains(n))
    };
    let (w, h) = (edge(width)?, edge(height)?);
    (w * h <= 16_777_216).then_some((w, h))
}

#[cfg(test)]
#[test]
fn viewport_limits() {
    assert_eq!(parse("3840X2160"), Some((3840, 2160)));
    for bad in [
        "0x1",
        "1x-1",
        "1x+1",
        "800x",
        "1x2x3",
        "8193x1",
        "8192x8192",
    ] {
        assert_eq!(parse(bad), None, "{bad}");
    }
}
