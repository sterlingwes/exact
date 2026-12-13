//! State `if`, `match` and `for` instances own survives a replacement at the
//! same row keys (`instance/owned.rs`), as root state does.
use super::*;
use crate::Event;
use exact_kernel::Kernel;

/// A server canvas's shape: a component with its own state, used inside a
/// route arm and in keyed rows. `{banner}` is what a backend changes.
fn canvas(banner: &str, open_type: &str) -> String {
    format!(
        r#"component App
  state route = "home"
  view
    column
      text "{banner}"
      if route == "home"
        Disclosure(label="kinds")
        for k in ["a", "b"] key=k
          Disclosure(label=k)
component Disclosure
  props
    label: string
  state open = {open_type}
  action flip
    open = {flip}
  view
    column
      button press=flip testId=`flip-${{label}}`
        text label
      if {shown}
        text "body" testId=`body-${{label}}`
"#,
        shown = if open_type == "false" {
            "open"
        } else {
            "open > 0"
        },
        flip = if open_type == "false" {
            "not open"
        } else {
            "open + 1"
        },
    )
}

fn boot(source: &str) -> Runner<()> {
    Runner::boot(
        contract::compile(source).unwrap(),
        (),
        Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap()
}

fn replace(r: &Runner<()>, source: &str) -> Runner<()> {
    let carried = r.carry();
    Runner::boot_carrying(
        contract::compile(source).unwrap(),
        (),
        Kernel::with_monospace(),
        &carried,
        Default::default(),
        "/",
    )
    .unwrap()
}

fn press(r: &mut Runner<()>, id: &str) {
    let k = r.kernel();
    let view = k.node_by_key(k.find_by_test_id(id)[0]).unwrap().id;
    r.dispatch(view, Event::Press).unwrap();
}

fn shown(r: &Runner<()>, id: &str) -> bool {
    !r.kernel().find_by_test_id(id).is_empty()
}

#[test]
fn an_arm_and_its_rows_keep_their_own_state_across_a_replacement() {
    let mut r = boot(&canvas("Room 3 is busy", "false"));
    press(&mut r, "flip-kinds");
    press(&mut r, "flip-b");
    assert!(shown(&r, "body-kinds") && shown(&r, "body-b") && !shown(&r, "body-a"));
    let replaced = replace(&r, &canvas("Room 3 is free", "false"));
    assert!(
        shown(&replaced, "body-kinds"),
        "the arm's component kept `open`"
    );
    assert!(
        shown(&replaced, "body-b") && !shown(&replaced, "body-a"),
        "each row kept its own"
    );
}

#[test]
fn a_slot_whose_type_changed_starts_from_its_initializer() {
    let mut r = boot(&canvas("Room 3 is busy", "false"));
    press(&mut r, "flip-kinds");
    let replaced = replace(&r, &canvas("Room 3 is busy", "0"));
    assert!(!shown(&replaced, "body-kinds"));
}

#[test]
fn instances_built_after_the_replacement_start_fresh() {
    let source = r#"component App
  state on = true
  action toggle
    on = not on
  view
    column
      button press=toggle testId="toggle"
        text "t"
      if on
        Disclosure()
component Disclosure
  state open = false
  action flip
    open = not open
  view
    column
      button press=flip testId="flip"
        text "x"
      if open
        text "body" testId="body"
"#;
    let mut r = boot(source);
    press(&mut r, "flip");
    let mut replaced = replace(&r, source);
    assert!(shown(&replaced, "body"));
    press(&mut replaced, "toggle");
    press(&mut replaced, "toggle");
    assert!(
        !shown(&replaced, "body"),
        "a new instance takes its initializer"
    );
}
