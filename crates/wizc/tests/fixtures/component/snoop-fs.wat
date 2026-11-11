(module
  (import "wasi:filesystem/types@0.2.0" "read-file" (func $read (param i32 i32 i32)))
  (memory (export "memory") 1)
  (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32) (i32.const 64))
  (func (export "run") (result i32)
    (call $read (i32.const 0) (i32.const 0) (i32.const 8))
    (i32.const 8)))
