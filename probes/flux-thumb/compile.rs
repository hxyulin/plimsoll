//! Compile a fixed-width Rust function without passing Flux's hosted runtime to a bare-metal target.
#![forbid(unsafe_code)]

fn main() {
    let source = concat!(
        include_str!("latch.rs"),
        "\nfn main() { let _ = latch(1, 2); }"
    );
    let (_, _, hir) = flux_hir::lower_text("latch.rs", source);
    assert!(hir.diagnostics.is_empty(), "{:?}", hir.diagnostics);
    let typed = flux_mir::check_file(&hir);
    assert!(typed.diagnostics.is_empty(), "{:?}", typed.diagnostics);
    let mir = flux_mir::build_file(&hir, &typed);
    assert!(mir.diagnostics.is_empty(), "{:?}", mir.diagnostics);
    let module = flux_codegen::lower_module(&hir, &typed, &mir).unwrap();

    // Only this leaf has the same representation in the hosted and embedded data layouts.
    let mut leaf = keel_ir::Module::default();
    let latch = module
        .functions
        .into_iter()
        .find(|f| f.name == "latch")
        .unwrap();
    leaf.functions.push(latch);
    let assembly = keel_codegen::thumb::compile(&leaf).unwrap();
    let object =
        keel_asm::assemble_source_for(keel_ir::Target::Thumbv7emNoneEabi, &assembly).unwrap();
    std::fs::write("flux.o", object).unwrap();
}
