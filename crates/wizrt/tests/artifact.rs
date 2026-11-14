use wizrt::{
    Body, Builtin, Callee, Image, Instruction as I, TargetDriver, ValueType as T, decode, encode,
    run,
};

#[derive(Default)]
struct Capture {
    stdout: String,
    stderr: String,
    fail: bool,
}

impl TargetDriver for Capture {
    type Error = &'static str;

    wizrt::refuse_all_but_console!();

    fn stdout(&mut self, text: &str) -> Result<(), Self::Error> {
        if self.fail {
            return Err("write refused");
        }
        self.stdout.push_str(text);
        Ok(())
    }

    fn stderr(&mut self, text: &str) -> Result<(), Self::Error> {
        if self.fail {
            return Err("write refused");
        }
        self.stderr.push_str(text);
        Ok(())
    }
}

fn entry_body(registers: u32, code: Vec<I>) -> Body {
    Body::new(vec![], T::Unit, registers, code).unwrap()
}

fn hello() -> Image {
    Image::new(
        0,
        vec!["hello".to_string()],
        vec![entry_body(
            2,
            vec![
                I::String { dst: 0, string: 0 },
                builtin_call(1, Builtin::Print, 0),
                I::Return { src: 1 },
            ],
        )],
    )
    .unwrap()
}

fn builtin_call(dst: u32, builtin: Builtin, arguments: u32) -> I {
    I::Call {
        dst,
        callee: Callee::Builtin(builtin),
        arguments,
        count: 1,
    }
}

#[test]
fn canonical_bytes_round_trip_and_run_without_compiler_state() {
    let image = hello();
    let bytes = encode(&image).unwrap();
    assert_eq!(decode(&bytes), Ok(image));

    let mut driver = Capture::default();
    assert!(run(&bytes, &mut driver).is_ok());
    assert_eq!(driver.stdout, "hello\n");
    assert!(driver.stderr.is_empty());
}
