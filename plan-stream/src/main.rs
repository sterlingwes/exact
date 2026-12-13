//! `exact-plan-stream`: split a compiled plan into its chunk stream, print
//! its requirements manifest, or assemble a stream's prefix for debugging.

use exact_plan::Plan;
use exact_plan_stream::{
    encode_stream, split, Assembler, Chunk, FrameReader, Granularity, Manifest,
};
use std::process::ExitCode;

const USAGE: &str = "usage:
  exact-plan-stream split <app.plan> [--max-depth N] [--max-nodes N] -o <stream>
  exact-plan-stream manifest <app.plan>
  exact-plan-stream assemble <stream> --upto <k> -o <partial.plan>
  exact-plan-stream chunks <stream>";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("split") => split_command(&args[1..]),
        Some("manifest") => manifest_command(&args[1..]),
        Some("assemble") => assemble_command(&args[1..]),
        Some("chunks") => chunks_command(&args[1..]),
        Some("--help" | "-h") => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        _ => Err(USAGE.to_string()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

fn split_command(args: &[String]) -> Result<(), String> {
    let mut input = None;
    let (mut output, mut granularity) = (None, Granularity::default());
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .ok_or_else(|| format!("{arg} needs a value\n{USAGE}"))
        };
        match arg.as_str() {
            "--max-depth" => granularity.max_depth = Some(number(value()?)?),
            "--max-nodes" => granularity.max_nodes = Some(number(value()?)?),
            "-o" => output = Some(value()?.clone()),
            _ if input.is_none() && !arg.starts_with('-') => input = Some(arg.clone()),
            _ => return Err(USAGE.into()),
        }
    }
    let (Some(input), Some(output)) = (input, output) else {
        return Err(USAGE.into());
    };
    let plan = read_plan(&input)?;
    let chunks = split(&plan, granularity).map_err(|e| e.to_string())?;
    let stream = encode_stream(&chunks);
    std::fs::write(&output, &stream).map_err(|e| format!("{output}: {e}"))?;
    eprintln!(
        "{} chunks, {} bytes (the plan is {} bytes)",
        chunks.len(),
        stream.len(),
        plan.encode().len()
    );
    Ok(())
}

fn manifest_command(args: &[String]) -> Result<(), String> {
    let [input] = args else {
        return Err(USAGE.into());
    };
    println!("{}", Manifest::of(&read_plan(input)?).to_json());
    Ok(())
}

fn assemble_command(args: &[String]) -> Result<(), String> {
    let [input, upto, k, o, output] = args else {
        return Err(USAGE.into());
    };
    if upto != "--upto" || o != "-o" {
        return Err(USAGE.into());
    }
    let k: u32 = number(k)?;
    let stream = std::fs::read(input).map_err(|e| format!("{input}: {e}"))?;
    let mut frames = FrameReader::default();
    frames.push(&stream);
    let mut assembler = Assembler::new();
    for _ in 0..=k {
        let chunk = frames
            .next_chunk()
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("{input} has fewer than {} chunks", k + 1))?;
        assembler.apply(chunk).map_err(|e| e.to_string())?;
    }
    let assembled = assembler.assemble().map_err(|e| e.to_string())?;
    let bytes = assembled.plan.encode();
    std::fs::write(output, &bytes).map_err(|e| format!("{output}: {e}"))?;
    eprintln!(
        "chunks 0..={k}: {} nodes, {} pending, {} bytes{}",
        assembled.plan.nodes.len(),
        assembled.pending,
        bytes.len(),
        if assembled.done { ", complete" } else { "" }
    );
    Ok(())
}

fn chunks_command(args: &[String]) -> Result<(), String> {
    let [input] = args else {
        return Err(USAGE.into());
    };
    let stream = std::fs::read(input).map_err(|e| format!("{input}: {e}"))?;
    let mut frames = FrameReader::default();
    frames.push(&stream);
    let mut seq = 0;
    while let Some(chunk) = frames.next_chunk().map_err(|e| e.to_string())? {
        let bytes = chunk.encode().len() + 5;
        let what = match &chunk {
            Chunk::Preamble(_) => "preamble".to_string(),
            Chunk::Subtree(s) => format!("subtree of node {}", s.fills),
            Chunk::Done(_) => "done".to_string(),
        };
        println!(
            "{seq:>4}  {bytes:>8} bytes  {:>4} nodes  {:>4} pending  {what}",
            chunk.nodes(),
            chunk.pending()
        );
        seq += 1;
    }
    Ok(())
}

fn read_plan(path: &str) -> Result<Plan, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    Plan::decode(&bytes)
        .or_else(|_| Plan::decode_terminal(&bytes))
        .map_err(|e| format!("{path}: {e:?}"))
}

fn number(text: &str) -> Result<u32, String> {
    text.parse().map_err(|_| format!("not a number: {text}"))
}
