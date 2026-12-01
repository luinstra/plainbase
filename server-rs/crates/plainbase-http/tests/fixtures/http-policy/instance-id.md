The instance identity is readable but cannot be replaced by a caller.

```compile_fail,E0616
use plainbase_http::ManagedHttpPolicy;

let mut policy = ManagedHttpPolicy::new(String::new());
policy.instance_id = String::new();
```
