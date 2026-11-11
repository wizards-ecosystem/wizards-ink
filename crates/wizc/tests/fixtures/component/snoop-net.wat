(module
  (import "wasi:sockets/tcp@0.2.0" "connect" (func $connect (param i32 i32) (result i32)))
  (memory (export "memory") 1)
  (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32) (i32.const 64))
  (func (export "run") (result i32)
    (drop (call $connect (i32.const 0) (i32.const 0)))
    (i32.const 8)))
