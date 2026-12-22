struct Transaction {
    name: String,
    balance: i64,
    complete: bool,
}

impl Transaction {
    fn begin(name: &str, balance: i64) -> Self {
        println!("begin {name}");
        Transaction {
            name: name.to_string(),
            balance,
            complete: false,
        }
    }

    fn apply(&mut self, amount: i64) -> Result<(), String> {
        let balance = self.balance + amount;
        if balance < 0 {
            return Err(format!("short by {}", -balance));
        }
        self.balance = balance;
        Ok(())
    }
}

impl Drop for Transaction {
    fn drop(&mut self) {
        if self.complete {
            println!("commit {} at {}", self.name, self.balance);
        } else {
            println!("rollback {}", self.name);
        }
    }
}

fn transfer(name: &str, balance: i64, amounts: &[i64]) -> Result<i64, String> {
    let mut transaction = Transaction::begin(name, balance);
    for &amount in amounts {
        transaction.apply(amount)?;
    }
    transaction.complete = true;
    Ok(transaction.balance)
}

fn main() {
    let mut balance = 100;
    for (name, amounts) in [("rent", &[-30, 20][..]), ("trip", &[-60, -50, 40])] {
        match transfer(name, balance, amounts) {
            Ok(left) => {
                balance = left;
                println!("{name} left {left}");
            }
            Err(error) => println!("{name} failed: {error}"),
        }
    }
    println!("balance {balance}");
}
