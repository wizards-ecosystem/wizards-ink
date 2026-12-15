#[cfg(not(target_family = "wasm"))]
mod native {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::mpsc;
    use std::time::Instant;

    use wizc::authority::CheckedLaunch;
    use wizc::interp::ModuleUnit;
    use wizc::project::{self, ModuleData};
    use wizc::vm;
    use wizexec::authority::Launch;
    use wizexec::authority::record::LaunchRecord;
    use wizexec::execution::ExecutionProfile;
    use wizexec::foreign::native::libraries::host_triple;
    use wizexec::foreign::sources::{LockedLibrary, Sources};
    use wizexec::runtime::ProductionDriver;

    const USAGE: &str = "usage: runtime_bench vm <main.wzi> [<module.wzi>...] [--library name=path]... [--warmups N] [--samples N]\n       runtime_bench count|count-native <main.wzi> [<module.wzi>...]|<project> [--library name=path]... [-- <argument>...]\n       runtime_bench rust <workload> [--warmups N] [--samples N]";

    #[derive(serde::Serialize)]
    struct Setup {
        parse: u64,
        check: u64,
        compile: u64,
    }

    #[derive(serde::Serialize)]
    struct Report {
        implementation: &'static str,
        workload: String,
        warmups: usize,
        samples_ns: Vec<u64>,
        checksum: String,
        detail: Vec<String>,
        latency: Vec<String>,
        setup: Option<Setup>,
        peak_rss_before_samples: Option<u64>,
        peak_rss: Option<u64>,
    }

    struct Options {
        positional: Vec<String>,
        libraries: Vec<(String, PathBuf)>,
        arguments: Vec<String>,
        warmups: usize,
        samples: usize,
    }

    pub(super) fn main() -> Result<(), String> {
        let mut args = std::env::args().skip(1);
        let mode = args.next().ok_or(USAGE)?;
        let options = options(args)?;
        let report = match mode.as_str() {
            "vm" => serde_json::to_string(&vm_report(&options)?),
            "rust" => serde_json::to_string(&rust_report(&options)?),
            "count" => serde_json::to_string(&count_report(&options, false)?),
            "count-native" => serde_json::to_string(&count_report(&options, true)?),
            _ => return Err(USAGE.to_string()),
        };
        println!("{}", report.map_err(|error| error.to_string())?);
        Ok(())
    }

    fn options(mut args: impl Iterator<Item = String>) -> Result<Options, String> {
        let mut options = Options {
            positional: Vec::new(),
            libraries: Vec::new(),
            arguments: Vec::new(),
            warmups: 2,
            samples: 7,
        };
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--warmups" | "--samples" => {
                    let value = args
                        .next()
                        .and_then(|value| value.parse().ok())
                        .ok_or_else(|| format!("{arg} takes a count"))?;
                    if arg == "--warmups" {
                        options.warmups = value;
                    } else {
                        options.samples = value;
                    }
                }
                "--library" => {
                    let value = args.next().ok_or("--library takes name=path")?;
                    let (name, path) = value.split_once('=').ok_or("--library takes name=path")?;
                    options
                        .libraries
                        .push((name.to_string(), PathBuf::from(path)));
                }
                "--" => options.arguments.extend(args.by_ref()),
                _ => options.positional.push(arg),
            }
        }
        if options.samples == 0 || options.positional.is_empty() {
            return Err(USAGE.to_string());
        }
        Ok(options)
    }

    #[derive(serde::Serialize)]
    struct Counted {
        workload: String,
        output: String,
        image_bytes: usize,
        counters: wizexec::interp::heap::RuntimeCounters,
    }

    /// One run's counters, on the VM or as the executable's code loaded in process.
    fn count_report(options: &Options, native: bool) -> Result<Counted, String> {
        let (modules, checked, _) = checked_workload(options)?;
        let units: Vec<ModuleUnit<'_>> = modules.iter().map(ModuleData::unit).collect();
        let program = if native {
            vm::compile_mono(&checked, &units)
        } else {
            vm::compile(&checked, &units)
        }
        .map_err(|error| error.to_string())?;
        if std::env::var_os("WIZZY_BENCH_DUMP").is_some() {
            for (id, body) in program.bodies().iter().enumerate() {
                eprintln!("body {id} {}", body.name);
                for (pc, op) in body.code.iter().enumerate() {
                    eprintln!("{pc:04} {op:?}");
                }
            }
        }
        let image_bytes = wizir::image::encode(&program)
            .map_err(|error| error.to_string())?
            .len();
        let mut launch = Launch::unflagged_for(&program);
        if let Some(sources) = sources(&options.libraries)? {
            launch = launch.with_components(sources);
        }
        let record = LaunchRecord {
            launch,
            profile: ExecutionProfile::default(),
        };
        let loaded = native
            .then(|| wizgen::load(&program, &record))
            .transpose()?;
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let arguments = std::iter::once(options.positional[0].clone())
            .chain(options.arguments.iter().cloned())
            .collect();
        let mut driver = ProductionDriver::new(arguments, 7, &mut stdout, &mut stderr);
        wizc::memory::reset_runtime_counters();
        let outcome = match &loaded {
            Some(loaded) => {
                let (program, code, record) = loaded.run_inputs();
                wizbin::run_program::<wizbin::Core>(program, code, record, &mut driver)
            }
            None => vm::run_compiled_main(&program, &record.launch, &mut driver, record.profile),
        };
        let counters = wizc::memory::runtime_counters();
        wizc::memory::stop_runtime_counters();
        drop(driver);
        if let Some(failure) = outcome.failure {
            return Err(failure);
        }
        Ok(Counted {
            workload: options.positional[0].clone(),
            output: String::from_utf8(stdout).map_err(|error| error.to_string())?,
            image_bytes,
            counters,
        })
    }

    fn run_vm(
        checked: &wizc::check::Checked,
        units: &[ModuleUnit<'_>],
        sources: Option<&Sources>,
        options: &Options,
    ) -> Result<String, String> {
        let mut launch = Launch::unflagged(checked, units).map_err(|error| error.to_string())?;
        if let Some(sources) = sources {
            launch = launch.with_components(sources.clone());
        }
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let arguments = std::iter::once(options.positional[0].clone())
            .chain(options.arguments.iter().cloned())
            .collect();
        let mut driver = ProductionDriver::new(arguments, 7, &mut stdout, &mut stderr);
        let outcome = vm::run_main_with_profile(
            checked,
            units,
            &launch,
            &mut driver,
            ExecutionProfile::default(),
        );
        drop(driver);
        if let Some(failure) = outcome.failure {
            return Err(failure);
        }
        String::from_utf8(stdout).map_err(|error| error.to_string())
    }

    /// The checked modules, with the parse and check times in nanoseconds.
    type Workload = (Vec<ModuleData>, wizc::check::Checked, (u64, u64));

    fn checked_workload(options: &Options) -> Result<Workload, String> {
        let started = Instant::now();
        let root = Path::new(&options.positional[0]);
        if root.is_dir() {
            let (modules, entry) =
                project::load_project(root).map_err(|error| error.to_string())?;
            let parse_ns = nanos(started);
            let started = Instant::now();
            let checked =
                project::check_modules(&modules, entry).map_err(|error| error.to_string())?;
            return Ok((modules, checked, (parse_ns, nanos(started))));
        }
        let mut modules = Vec::new();
        for (index, file) in options.positional.iter().enumerate() {
            let source =
                std::fs::read_to_string(file).map_err(|error| format!("{file}: {error}"))?;
            let name = if index == 0 {
                "main".to_string()
            } else {
                Path::new(file)
                    .file_stem()
                    .map_or_else(String::new, |stem| stem.to_string_lossy().into_owned())
            };
            modules.push(
                project::analyze_source(&name, &format!("{name}.wzi"), source)
                    .map_err(|error| error.to_string())?,
            );
        }
        let modules = project::with_prelude(modules).map_err(|error| error.to_string())?;
        let parse_ns = nanos(started);

        let started = Instant::now();
        let checked = project::check_modules(&modules, 0).map_err(|error| error.to_string())?;
        let mut diagnostics: Vec<String> = Vec::new();
        for module in &modules {
            diagnostics.extend(
                module
                    .syntax_diagnostics()
                    .iter()
                    .map(|d| d.message.clone()),
            );
        }
        for tables in checked.module_tables() {
            diagnostics.extend(
                tables
                    .diagnostics
                    .iter()
                    .map(|d| format!("{}: {}", d.code, d.message)),
            );
        }
        if !diagnostics.is_empty() {
            return Err(format!("workload does not check clean: {diagnostics:?}"));
        }
        let check_ns = nanos(started);
        Ok((modules, checked, (parse_ns, check_ns)))
    }

    fn vm_report(options: &Options) -> Result<Report, String> {
        let (modules, checked, (parse_ns, check_ns)) = checked_workload(options)?;
        let units: Vec<ModuleUnit<'_>> = modules.iter().map(ModuleData::unit).collect();
        let started = Instant::now();
        vm::compile(&checked, &units).map_err(|error| error.to_string())?;
        let compile_ns = nanos(started);

        let sources = sources(&options.libraries)?;
        let run = || run_vm(&checked, &units, sources.as_ref(), options);
        let mut report = measure("wizzy-vm", &options.positional[0], options, run)?;
        report.setup = Some(Setup {
            parse: parse_ns,
            check: check_ns,
            compile: compile_ns,
        });
        Ok(report)
    }

    fn sources(libraries: &[(String, PathBuf)]) -> Result<Option<Sources>, String> {
        if libraries.is_empty() {
            return Ok(None);
        }
        // A launch reads libraries from under one root, so the first library's directory is it.
        let root = libraries[0]
            .1
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let mut locked = Vec::new();
        for (name, path) in libraries {
            let bytes =
                std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
            let relative = path
                .strip_prefix(&root)
                .map_err(|_| format!("{} is not under {}", path.display(), root.display()))?;
            locked.push(LockedLibrary {
                library: name.clone(),
                triple: host_triple(),
                sha256: wizexec::sha256::sha256(&bytes),
                path: relative.to_path_buf(),
            });
        }
        Ok(Some(Sources {
            root,
            components: Vec::new(),
            libraries: locked,
        }))
    }

    fn rust_report(options: &Options) -> Result<Report, String> {
        let name = options.positional[0].as_str();
        let work: fn() -> String = match name {
            "json" => json,
            "strings" => strings,
            "maps" => maps,
            "interfaces" => interfaces,
            "channels" => channels,
            "graph" => graph,
            "zstd_control" => zstd_control,
            "zstd_pure" => zstd_pure,
            _ => return Err(format!("no Rust baseline named `{name}`")),
        };
        measure("rust", name, options, || Ok(work()))
    }

    fn measure(
        implementation: &'static str,
        workload: &str,
        options: &Options,
        run: impl Fn() -> Result<String, String>,
    ) -> Result<Report, String> {
        for _ in 0..options.warmups {
            run()?;
        }
        let peak_rss_before_samples = peak_rss();
        let mut samples_ns = Vec::new();
        let mut output = String::new();
        let mut latency = Vec::new();
        for _ in 0..options.samples {
            let started = Instant::now();
            let printed = run()?;
            samples_ns.push(nanos(started));
            let mut current = String::new();
            for line in printed.lines() {
                if let Some(value) = line.strip_prefix("latency ") {
                    latency.push(value.to_string());
                } else {
                    current.push_str(line);
                    current.push('\n');
                }
            }
            if !output.is_empty() && current != output {
                return Err("workload output changed between samples".to_string());
            }
            output = current;
        }
        let mut checksum = None;
        let mut detail = Vec::new();
        for line in output.lines() {
            if let Some(value) = line.strip_prefix("checksum ") {
                checksum = Some(value.to_string());
            } else if let Some(value) = line.strip_prefix("detail ") {
                detail.push(value.to_string());
            }
        }
        Ok(Report {
            implementation,
            workload: workload.to_string(),
            warmups: options.warmups,
            samples_ns,
            checksum: checksum.ok_or("workload printed no checksum line")?,
            detail,
            latency,
            setup: None,
            peak_rss_before_samples,
            peak_rss: peak_rss(),
        })
    }

    fn nanos(started: Instant) -> u64 {
        u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX)
    }

    #[cfg(unix)]
    fn peak_rss() -> Option<u64> {
        // SAFETY: an all-zero `rusage` is a valid value for getrusage to fill in.
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        // SAFETY: `usage` is a live, writable `rusage`.
        if unsafe { libc::getrusage(libc::RUSAGE_SELF, &raw mut usage) } != 0 {
            return None;
        }
        let units = if cfg!(target_os = "macos") { 1 } else { 1024 };
        u64::try_from(usage.ru_maxrss).ok().map(|peak| peak * units)
    }

    #[cfg(not(unix))]
    fn peak_rss() -> Option<u64> {
        None
    }

    const RECORDS: usize = 1500;

    #[derive(serde::Serialize, serde::Deserialize)]
    struct Record {
        id: i64,
        name: String,
        score: i64,
        tags: Vec<String>,
    }

    fn json() -> String {
        let parts: Vec<String> = (0..RECORDS as i64)
            .map(|i| {
                format!(
                    "{{\"id\":{i},\"name\":\"user{i}\",\"score\":{},\"tags\":[\"a{}\",\"b{}\"]}}",
                    i * 7 % 1000,
                    i % 5,
                    i % 3
                )
            })
            .collect();
        let text = format!("[{}]", parts.join(","));
        let records: Vec<Record> = serde_json::from_str(&text).expect("the document is valid");
        let total: i64 = records
            .iter()
            .map(|record| record.id + record.score + record.tags.len() as i64)
            .sum();
        let written = serde_json::to_string(&records).expect("records serialize");
        format!("checksum {}\n", total + written.len() as i64)
    }

    fn strings() -> String {
        let mut total = 0usize;
        let mut parts: Vec<String> = Vec::new();
        for i in 0..30000 {
            let raw = format!("  Item{} Of THE Quick Brown fox {i}  ", i % 97);
            let clean = raw.trim().to_lowercase();
            total += clean.split(' ').count();
            if clean.contains("fox 4") {
                total += 1;
            }
            let swapped = clean.replace("fox", "cat");
            total += swapped.len();
            if i % 10 == 0 {
                parts.push(swapped);
            }
        }
        let joined = parts.join("|");
        total += joined.len() + joined.split('|').count();
        format!("checksum {total}\n")
    }

    fn maps() -> String {
        let mut table: HashMap<i64, i64> = HashMap::new();
        for i in 0..100_000 {
            table.insert(i * 7919 % 100_003, i);
        }
        let mut total: i64 = (0..100_000)
            .map(|i| table.get(&i).copied().unwrap_or(0))
            .sum();
        let mut names: HashMap<String, i64> = HashMap::new();
        for i in 0..50_000 {
            *names.entry(format!("key{}", i % 5000)).or_insert(0) += i;
        }
        for (key, value) in &names {
            total += value + key.len() as i64;
        }
        total += (table.len() + names.len()) as i64;
        format!("checksum {total}\n")
    }

    trait Area {
        fn area(&self) -> i64;
    }

    struct Square(i64);
    struct Rect(i64, i64);
    struct Triangle(i64, i64);

    impl Area for Square {
        fn area(&self) -> i64 {
            self.0 * self.0
        }
    }

    impl Area for Rect {
        fn area(&self) -> i64 {
            self.0 * self.1
        }
    }

    impl Area for Triangle {
        fn area(&self) -> i64 {
            self.0 * self.1 / 2
        }
    }

    fn total_area<T: Area>(values: &[T]) -> i64 {
        values.iter().map(Area::area).sum()
    }

    fn interfaces() -> String {
        let squares: Vec<Square> = (0..20000).map(|i| Square(i % 13 + 1)).collect();
        let rects: Vec<Rect> = (0..20000).map(|i| Rect(i % 7 + 1, i % 11 + 1)).collect();
        let triangles: Vec<Triangle> = (0..20000)
            .map(|i| Triangle(i % 17 + 1, i % 5 + 1))
            .collect();
        let mut total = 0;
        for _ in 0..10 {
            total += total_area(&squares) + total_area(&rects) + total_area(&triangles);
        }
        format!("checksum {total}\n")
    }

    fn channels() -> String {
        let (sender, receiver) = mpsc::sync_channel::<i64>(64);
        let producers: Vec<_> = (0..4)
            .map(|index| {
                let sender = sender.clone();
                std::thread::spawn(move || {
                    for n in index * 20000..(index + 1) * 20000 {
                        sender.send(n).expect("the receiver is alive");
                    }
                })
            })
            .collect();
        drop(sender);
        let total: i64 = receiver.iter().take(80000).sum();
        for producer in producers {
            producer.join().expect("a producer finished");
        }
        format!("checksum {total}\n")
    }

    fn graph() -> String {
        let count = 20000usize;
        let intern: HashMap<String, usize> = (0..count).map(|i| (format!("mod{i}"), i)).collect();
        let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); count];
        let mut indegree = vec![3usize; count];
        indegree[0] = 0;
        let mut level = vec![0usize; count];
        for i in 1..count {
            for name in [(i * 7 + 3) % i, (i * 13 + 5) % i, i - 1] {
                let dependency = intern.get(&format!("mod{name}")).copied().unwrap_or(0);
                dependents[dependency].push(i);
            }
        }
        let mut queue = vec![0usize];
        let mut head = 0;
        let mut order = 0usize;
        while head < queue.len() {
            let node = queue[head];
            head += 1;
            order = (order * 31 + node) % 1_000_000_007;
            for &next in &dependents[node] {
                level[next] = level[next].max(level[node] + 1);
                indegree[next] -= 1;
                if indegree[next] == 0 {
                    queue.push(next);
                }
            }
        }
        let depth: usize = level.iter().sum();
        format!("checksum {}\n", order + depth + queue.len())
    }

    fn sample(rows: i64) -> Vec<u8> {
        let parts: Vec<String> = (0..rows)
            .map(|at| format!("wizzy {} note {}\n", at % 53, at * 7 % 211))
            .collect();
        parts.join("").into_bytes()
    }

    fn fnv(data: &[u8]) -> u64 {
        data.iter().fold(2_166_136_261u64, |hash, &byte| {
            (hash ^ u64::from(byte)) * 16_777_619 % 4_294_967_296
        })
    }

    fn zstd_control() -> String {
        let body = sample(12000);
        format!("detail raw {}\nchecksum {}\n", body.len(), fnv(&body))
    }

    fn slot(data: &[u8], at: usize) -> usize {
        (usize::from(data[at]) * 506_832_829
            + usize::from(data[at + 1]) * 65599
            + usize::from(data[at + 2]) * 257
            + usize::from(data[at + 3]))
            % 4096
    }

    fn lz_compress(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut table = vec![-1i64; 4096];
        let mut at = 0;
        while at < data.len() {
            let mut best = 0;
            let mut from = 0;
            if at + 4 <= data.len() {
                let h = slot(data, at);
                let candidate = table[h];
                table[h] = at as i64;
                if candidate >= 0 && at as i64 - candidate < 65536 {
                    let candidate = candidate as usize;
                    let mut length = 0;
                    while at + length < data.len()
                        && length < 255
                        && data[candidate + length] == data[at + length]
                    {
                        length += 1;
                    }
                    if length >= 4 {
                        best = length;
                        from = candidate;
                    }
                }
            }
            if best >= 4 {
                let offset = at - from;
                out.extend([1, (offset / 256) as u8, (offset % 256) as u8, best as u8]);
                at += best;
            } else {
                out.extend([0, data[at]]);
                at += 1;
            }
        }
        out
    }

    fn lz_decompress(packed: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut at = 0;
        while at < packed.len() {
            if packed[at] == 0 {
                out.push(packed[at + 1]);
                at += 2;
            } else {
                let offset = usize::from(packed[at + 1]) * 256 + usize::from(packed[at + 2]);
                let length = usize::from(packed[at + 3]);
                let start = out.len() - offset;
                for i in 0..length {
                    out.push(out[start + i]);
                }
                at += 4;
            }
        }
        out
    }

    fn zstd_pure() -> String {
        let body = sample(12000);
        let packed = lz_compress(&body);
        let back = lz_decompress(&packed);
        assert_eq!(back, body, "round trip changed the data");
        format!(
            "detail compressed {} of {}\nchecksum {}\n",
            packed.len(),
            body.len(),
            fnv(&back)
        )
    }
}

#[cfg(not(target_family = "wasm"))]
fn main() -> Result<(), String> {
    native::main()
}

#[cfg(target_family = "wasm")]
fn main() -> Result<(), String> {
    Err("the runtime benchmark is unavailable on WebAssembly".to_string())
}
