(module
  (import "$root" "log" (func $log (param i32 i32)))
  (import "[export]wizzy:plugin/sessions" "[resource-new]session" (func $new (param i32) (result i32)))
  (import "[export]wizzy:plugin/sessions" "[resource-drop]session" (func $drop (param i32)))
  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 1024))
  (data (i32.const 64) "empty")
  (data (i32.const 80) "closed")
  (data (i32.const 96) "spinning")
  (data (i32.const 112) "settled")

  (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32)
    (local $ptr i32)
    (local.set $ptr
      (i32.and
        (i32.add (global.get $heap) (i32.sub (local.get 2) (i32.const 1)))
        (i32.sub (i32.const 0) (local.get 2))))
    (global.set $heap (i32.add (local.get $ptr) (local.get 3)))
    (local.get $ptr))

  (func $pair (param i32 i32) (result i32)
    (i32.store (i32.const 0) (local.get 0))
    (i32.store (i32.const 4) (local.get 1))
    (i32.const 0))
  (func (export "echo") (param i32 i32) (result i32)
    (call $pair (local.get 0) (local.get 1)))
  (func (export "echo-bytes") (param i32 i32) (result i32)
    (call $pair (local.get 0) (local.get 1)))

  (func (export "sum") (param $ptr i32) (param $len i32) (result i64)
    (local $total i64)
    (block $done
      (loop $next
        (br_if $done (i32.eqz (local.get $len)))
        (local.set $total
          (i64.add (local.get $total) (i64.extend_i32_u (i32.load (local.get $ptr)))))
        (local.set $ptr (i32.add (local.get $ptr) (i32.const 4)))
        (local.set $len (i32.sub (local.get $len) (i32.const 1)))
        (br $next)))
    (local.get $total))

  (func (export "half") (param $some i32) (param $value i32) (result i32)
    (i32.store8 (i32.const 0) (local.get $some))
    (i32.store (i32.const 4) (i32.div_s (local.get $value) (i32.const 2)))
    (i32.const 0))

  (func (export "wizzy:plugin/sessions#open") (param i32) (result i32)
    (call $new (local.get 0)))

  (func (export "wizzy:plugin/sessions#finish") (param i32) (result i32)
    (call $drop (local.get 0))
    (i32.const 7))

  (func (export "wizzy:plugin/sessions#finish-with") (param i32 i32) (result i32)
    (call $drop (local.get 0))
    (local.get 1))

  (func (export "wizzy:plugin/sessions#finish-after-check") (param i32 i32) (result i32)
    unreachable)

  (func (export "wizzy:plugin/sessions#[method]session.feed")
      (param $rep i32) (param $ptr i32) (param $len i32) (result i32)
    (call $log (local.get $ptr) (local.get $len))
    (if (i32.eqz (local.get $len))
      (then
        (i32.store8 (i32.const 16) (i32.const 1))
        (i32.store (i32.const 20) (i32.const 64))
        (i32.store (i32.const 24) (i32.const 5)))
      (else
        (i32.store8 (i32.const 16) (i32.const 0))
        (i32.store (i32.const 20) (local.get $ptr))
        (i32.store (i32.const 24) (local.get $len))))
    (i32.const 16))

  (func (export "wizzy:plugin/sessions#[method]session.width") (param i32) (result i32)
    (local.get 0))

  (func (export "wizzy:plugin/sessions#[dtor]session") (param i32)
    (call $log (i32.const 80) (i32.const 6))
    (if (i32.eq (local.get 0) (i32.const 41))
      (then (call $log (i32.const 112) (i32.const 7)))))

  (func (export "wizzy:plugin/sessions#explode")
    unreachable)

  (func (export "wizzy:plugin/sessions#spin")
    (call $log (i32.const 96) (i32.const 8))
    (call $log (i32.const 64) (i32.const 5))
    (loop $forever (br $forever))))
