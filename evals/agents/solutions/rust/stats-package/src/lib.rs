#[derive(Debug, PartialEq)]
pub struct EmptySample;

pub fn mean(xs: &[f64]) -> Result<f64, EmptySample> {
    if xs.is_empty() {
        return Err(EmptySample);
    }
    Ok(xs.iter().sum::<f64>() / xs.len() as f64)
}

pub fn median(xs: &[f64]) -> Result<f64, EmptySample> {
    let mut sorted = xs.to_vec();
    sorted.sort_by(f64::total_cmp);
    let middle = sorted.len() / 2;
    match sorted.len() {
        0 => Err(EmptySample),
        n if n % 2 == 1 => Ok(sorted[middle]),
        _ => mean(&sorted[middle - 1..=middle]),
    }
}
