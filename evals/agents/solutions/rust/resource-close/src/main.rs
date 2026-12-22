struct Connection {
    name: String,
    sent: Vec<String>,
}

impl Connection {
    fn open(name: &str) -> Result<Self, String> {
        if name.is_empty() {
            return Err("no name".to_string());
        }
        println!("opened {name}");
        Ok(Connection {
            name: name.to_string(),
            sent: Vec::new(),
        })
    }

    fn send(&mut self, message: &str) -> Result<(), String> {
        if message.is_empty() {
            return Err(format!("empty message on {}", self.name));
        }
        self.sent.push(message.to_string());
        Ok(())
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        println!("closed {} after {} messages", self.name, self.sent.len());
    }
}

fn session(name: &str, messages: &[&str]) -> Result<usize, String> {
    let mut connection = Connection::open(name)?;
    for message in messages {
        connection.send(message)?;
    }
    Ok(connection.sent.len())
}

fn main() {
    for (name, messages) in [
        ("good", &["hi", "there"][..]),
        ("bad", &["hi", "", "never"]),
    ] {
        match session(name, messages) {
            Ok(count) => println!("{name} sent {count}"),
            Err(error) => println!("{name} failed: {error}"),
        }
    }
}
