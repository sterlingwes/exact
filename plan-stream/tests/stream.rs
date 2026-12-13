//! A plan compiled from Contract, split, framed, fed back in awkward pieces:
//! every prefix assembles to a plan that validates and boots, state survives
//! the step from one prefix to the next, and the last plan is the original.

use exact_kernel::Kernel;
use exact_plan::{Plan, Value};
use exact_plan_stream::{
    encode_stream, split, Assembled, Assembler, Chunk, Granularity, Manifest, PENDING_TEST_ID,
};
use exact_runner::{Answer, DataError, DataSource, Request, Runner, Store};

const APP: &str = r#"shape Item
  id: string
  title: string
component App
  state on = false
  state count = 0
  resource items = items("all") as shape Item[]
  action toggle
    on = not on
  action bump
    count = count + 1
    haptic("success")
  action visit
    openURL("https://example.com")
  view
    column testId="root" padding=8 gap=4
      row testId="header" gap=8
        text "Streamed"
        button press=toggle testId="toggle"
          text "Toggle"
      column testId="body" flex=1
        if on
          column testId="on"
            text "On"
        else
          text "Off"
        for item in items key=item.id
          row testId="item" gap=4
            column
              text item.title
            button press=bump
              text "Bump"
      column testId="footer" height=40
        column
          column
            text count.toString()
            button press=visit
              text "Visit"
"#;

/// Answers `items` at once with three rows, counting the asks.
#[derive(Clone, Default)]
struct Items(std::rc::Rc<std::cell::Cell<u32>>);

impl DataSource for Items {
    fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
        Err(DataError::UnknownSource(source.into()))
    }

    fn answer(&mut self, _: &mut Store, source: &str, _: &[Value]) -> Result<Answer, DataError> {
        if source != "items" {
            return Err(DataError::UnknownSource(source.into()));
        }
        self.0.set(self.0.get() + 1);
        let row = |id: &str| Value::record(vec![Value::str(id), Value::str(&format!("Item {id}"))]);
        Ok(Answer::Now(Value::list(vec![row("a"), row("b"), row("c")])))
    }
}

/// Answers nothing yet: every resource stays pending.
struct Unanswered;

impl DataSource for Unanswered {
    fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
        Err(DataError::UnknownSource(source.into()))
    }

    fn answer(&mut self, _: &mut Store, _: &str, _: &[Value]) -> Result<Answer, DataError> {
        Ok(Answer::Later(Request::get("https://example.test/")))
    }
}

const GRANULARITIES: [Granularity; 4] = [
    Granularity {
        max_depth: None,
        max_nodes: None,
    },
    Granularity {
        max_depth: Some(0),
        max_nodes: None,
    },
    Granularity {
        max_depth: Some(1),
        max_nodes: None,
    },
    Granularity {
        max_depth: None,
        max_nodes: Some(3),
    },
];

fn plan() -> Plan {
    contract::compile(APP).unwrap()
}

/// Every plan the stream assembles, fed `piece` bytes at a time.
fn assemble(stream: &[u8], mut piece: impl FnMut() -> usize) -> Vec<Assembled> {
    let mut assembler = Assembler::new();
    let mut plans = Vec::new();
    let mut rest = stream;
    while !rest.is_empty() {
        let (now, later) = rest.split_at(piece().clamp(1, rest.len()));
        plans.extend(assembler.push(now).unwrap());
        rest = later;
    }
    assert!(assembler.is_done());
    plans
}

fn boot(plan: Plan) -> Runner<Items> {
    boot_with(plan, Items::default())
}

fn boot_with(plan: Plan, items: Items) -> Runner<Items> {
    Runner::boot(
        plan,
        items,
        Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap()
}

fn placeholders(r: &Runner<Items>) -> usize {
    r.kernel().find_by_test_id(PENDING_TEST_ID).len()
}

#[test]
fn the_last_plan_is_the_original_whatever_the_byte_splits() {
    let plan = plan();
    for granularity in GRANULARITIES {
        let chunks = split(&plan, granularity).unwrap();
        let stream = encode_stream(&chunks);
        let mut seed = 7u32;
        let splits: [&mut dyn FnMut() -> usize; 4] =
            [&mut || 1, &mut || 5, &mut || 4096, &mut || {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                (seed >> 16) as usize % 97
            }];
        for piece in splits {
            let plans = assemble(&stream, piece);
            assert_eq!(plans.len(), chunks.len(), "{granularity:?}");
            let last = plans.last().unwrap();
            assert!(last.done && last.pending == 0);
            assert_eq!(last.plan, plan, "{granularity:?}");
            assert_eq!(last.plan.encode(), plan.encode(), "{granularity:?}");
        }
    }
}

#[test]
fn finer_cuts_stream_more_chunks_outline_first() {
    let plan = plan();
    let whole = split(&plan, GRANULARITIES[0]).unwrap();
    assert_eq!(whole.len(), 3, "preamble, the tree, done");
    let fine = split(&plan, GRANULARITIES[1]).unwrap();
    assert!(fine.len() > whole.len());
    assert!(matches!(fine[0], Chunk::Preamble(_)));
    assert!(matches!(fine.last(), Some(Chunk::Done(_))));
    // Each subtree fills a placeholder an earlier chunk left.
    let mut pending = fine[0].pending();
    for chunk in &fine[1..fine.len() - 1] {
        assert!(pending > 0);
        pending = pending + chunk.pending() - 1;
    }
    assert_eq!(pending, 0);
}

#[test]
fn every_prefix_validates_and_boots_with_placeholders_where_subtrees_wait() {
    let plan = plan();
    for granularity in GRANULARITIES {
        let stream = encode_stream(&split(&plan, granularity).unwrap());
        for assembled in assemble(&stream, || 13) {
            let bytes = assembled.plan.encode();
            let decoded = Plan::decode(&bytes).unwrap();
            assert_eq!(decoded, assembled.plan);
            let r = boot(assembled.plan);
            assert!(r.kernel().find_first_by_test_id("root").is_some() || assembled.pending > 0);
            if assembled.pending == 0 {
                assert_eq!(placeholders(&r), 0);
                assert_eq!(r.kernel().find_by_test_id("item").len(), 3);
            } else {
                assert!(
                    placeholders(&r) > 0,
                    "{granularity:?} after {} chunks",
                    assembled.chunks
                );
            }
        }
    }
}

#[test]
fn state_set_while_streaming_survives_the_next_chunk() {
    let plan = plan();
    let stream = encode_stream(&split(&plan, GRANULARITIES[1]).unwrap());
    let plans = assemble(&stream, || 64);
    assert!(plans.len() > 3);
    let items = Items::default();
    let mut r = boot_with(plans[0].plan.clone(), items.clone());
    let mut expected = (false, 0.0);
    for (n, next) in plans.iter().enumerate().skip(1) {
        // Flip the toggle on even steps, count on odd ones.
        if n % 2 == 0 {
            r.act("toggle", vec![]).unwrap();
            expected.0 = !expected.0;
        } else {
            r.act("bump", vec![]).unwrap();
            expected.1 += 1.0;
        }
        let carried = r.carry();
        r = Runner::boot_carrying(
            next.plan.clone(),
            items.clone(),
            Kernel::with_monospace(),
            &carried,
            Default::default(),
            "/",
        )
        .unwrap();
        assert_eq!(
            r.slot("on"),
            Some(&Value::Bool(expected.0)),
            "after chunk {n}"
        );
        assert_eq!(
            r.slot("count"),
            Some(&Value::Number(expected.1)),
            "after chunk {n}"
        );
    }
    assert_eq!(placeholders(&r), 0);
    assert_eq!(r.kernel().find_first_by_test_id("on").is_some(), expected.0);
    // The settled answer is carried too: no chunk asks the source again.
    assert_eq!(items.0.get(), 1);
}

#[test]
fn the_manifest_lists_the_sources_and_commands_a_plan_uses() {
    let manifest = Manifest::of(&plan());
    assert_eq!(manifest.sources, ["items"]);
    assert_eq!(manifest.commands, ["haptic", "openURL"]);
    assert!(manifest.modules.is_empty());
    let chunks = split(&plan(), Granularity::default()).unwrap();
    assert_eq!(chunks[0].manifest(), Some(&manifest));
    let mut assembler = Assembler::new();
    assembler.push(&encode_stream(&chunks[..1])).unwrap();
    assert_eq!(assembler.manifest(), Some(&manifest));
}

#[test]
fn the_manifest_lists_native_modules() {
    let dir = std::env::temp_dir().join(format!("exact-plan-stream-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("node_modules/@exact")).unwrap();
    let package = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../packages/geolocation");
    std::os::unix::fs::symlink(
        package.canonicalize().unwrap(),
        dir.join("node_modules/@exact/geolocation"),
    )
    .unwrap();
    let source = dir.join("app.contract");
    std::fs::write(
        &source,
        r#"use getCurrentPosition, geolocationStatus, GeolocationPosition, GeolocationStatus from "@exact/geolocation"
component App
  resource status = geolocationStatus() as shape GeolocationStatus
  mutation located as shape GeolocationPosition
  action locate
    send located = getCurrentPosition(enableHighAccuracy=false)
  view
    column
      text status.state
      button press=locate
        text "Locate"
"#,
    )
    .unwrap();
    let compiled = contract::compile_path_all(&source, false);
    let _ = std::fs::remove_dir_all(&dir);
    let (plan, _) = compiled.unwrap_or_else(|e| panic!("{e:?}"));
    let manifest = Manifest::of(&plan);
    let modules: Vec<_> = manifest.modules.iter().map(|m| m.source.as_str()).collect();
    assert!(
        modules.contains(&"getCurrentPosition") && modules.contains(&"geolocationStatus"),
        "{modules:?}"
    );
    assert!(manifest
        .modules
        .iter()
        .all(|m| m.package == "@exact/geolocation"));
    assert!(manifest.sources.is_empty(), "{:?}", manifest.sources);
    let json = manifest.to_json();
    assert!(
        json.contains("\"source\": \"getCurrentPosition\""),
        "{json}"
    );
}

#[test]
fn the_kernel_ordinals_the_stream_names_are_the_kernels() {
    assert_eq!(
        exact_kernel::NodeType::View as u8,
        exact_plan_stream::VIEW_NODE_TYPE
    );
    assert_eq!(
        exact_kernel::PropId::TestId as u16,
        exact_plan_stream::TEST_ID_PROP
    );
}

#[test]
fn a_stream_out_of_order_is_refused() {
    let chunks = split(&plan(), GRANULARITIES[1]).unwrap();
    let mut assembler = Assembler::new();
    assert!(
        assembler.apply(chunks[1].clone()).is_err(),
        "a subtree before the preamble"
    );
    assembler.apply(chunks[0].clone()).unwrap();
    let last = chunks.last().unwrap().clone();
    assert!(
        assembler.apply(last).is_err(),
        "the end before the subtrees"
    );
    assert!(
        assembler.apply(chunks[2].clone()).is_err(),
        "a subtree out of sequence"
    );
}

#[test]
fn repository_apps_stream_and_boot_at_every_prefix() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    for app in ["messages", "shelf", "caltrain"] {
        let plan = contract::compile_path(&root.join(format!("apps/{app}/app.contract")))
            .unwrap_or_else(|e| panic!("{app}: {e}"));
        let granularity = Granularity {
            max_depth: Some(1),
            max_nodes: None,
        };
        let stream = encode_stream(&split(&plan, granularity).unwrap());
        let plans = assemble(&stream, || 1000);
        for assembled in &plans {
            Runner::boot(
                assembled.plan.clone(),
                Unanswered,
                Kernel::with_monospace(),
                Default::default(),
                "/",
            )
            .unwrap_or_else(|e| panic!("{app} after {} chunks: {e:?}", assembled.chunks));
        }
        assert_eq!(plans.last().unwrap().plan.encode(), plan.encode(), "{app}");
    }
}
