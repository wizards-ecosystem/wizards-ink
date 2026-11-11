(component
  (core module $m
    (func (export "run"))
    (func (export "callback") (param i32 i32 i32) (result i32) (i32.const 0)))
  (core instance $i (instantiate $m))
  (func $run (canon lift (core func $i "run") async (callback (core func $i "callback"))))
  (export "run" (func $run)))
