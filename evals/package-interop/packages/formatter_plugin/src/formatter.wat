(module
  (import "$root" "log" (func $log (param i32 i32)))
  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 1024))
  (data (i32.const 64) "tidied")
  (data (i32.const 80) "empty")

  (func $realloc (export "cabi_realloc") (param i32 i32 i32 i32) (result i32)
    (local $ptr i32)
    (local.set $ptr
      (i32.and
        (i32.add (global.get $heap) (i32.sub (local.get 2) (i32.const 1)))
        (i32.sub (i32.const 0) (local.get 2))))
    (global.set $heap (i32.add (local.get $ptr) (local.get 3)))
    (local.get $ptr))

  (func (export "tidy") (param $ptr i32) (param $len i32) (result i32)
    (local $out i32)
    (local $at i32)
    (local $byte i32)
    (if (i32.eqz (local.get $len))
      (then
        (i32.store8 (i32.const 16) (i32.const 1))
        (i32.store (i32.const 20) (i32.const 80))
        (i32.store (i32.const 24) (i32.const 5))
        (return (i32.const 16))))
    (local.set $out
      (call $realloc (i32.const 0) (i32.const 0) (i32.const 1) (local.get $len)))
    (block $done
      (loop $next
        (br_if $done (i32.ge_u (local.get $at) (local.get $len)))
        (local.set $byte (i32.load8_u (i32.add (local.get $ptr) (local.get $at))))
        (if (i32.eq (local.get $byte) (i32.const 12)) (then unreachable))
        (if (i32.eq (local.get $byte) (i32.const 9))
          (then (local.set $byte (i32.const 32))))
        (i32.store8 (i32.add (local.get $out) (local.get $at)) (local.get $byte))
        (local.set $at (i32.add (local.get $at) (i32.const 1)))
        (br $next)))
    (call $log (i32.const 64) (i32.const 6))
    (i32.store8 (i32.const 16) (i32.const 0))
    (i32.store (i32.const 20) (local.get $out))
    (i32.store (i32.const 24) (local.get $len))
    (i32.const 16)))
