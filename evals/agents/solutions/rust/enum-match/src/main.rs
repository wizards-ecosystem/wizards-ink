enum Report {
    Clear,
    Rain { millimetres: u32 },
    Snow { centimetres: u32 },
}

fn advice(report: &Report) -> String {
    match report {
        Report::Clear => "sunglasses".to_string(),
        Report::Rain { millimetres: ..10 } => "umbrella".to_string(),
        Report::Rain { .. } => "raincoat".to_string(),
        Report::Snow { centimetres } => format!("boots, {centimetres} cm"),
    }
}

fn main() {
    let reports = [
        Report::Clear,
        Report::Rain { millimetres: 4 },
        Report::Rain { millimetres: 25 },
        Report::Snow { centimetres: 12 },
    ];
    for report in &reports {
        println!("{}", advice(report));
    }
}
