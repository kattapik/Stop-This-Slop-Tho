use oxc_ast::AstKind;
use stst::{Context, Diagnostic};

fn no_while(ctx: &Context<'_>, out: &mut Vec<Diagnostic>) {
    for node in ctx.semantic.nodes().iter() {
        if let AstKind::WhileStatement(stmt) = node.kind() {
            out.push(Diagnostic::new(
                "example/no-while",
                stmt.span.start,
                "This module requires a bounded iteration count.",
                "Use a bounded for loop.",
            ));
        }
    }
}

fn main() -> std::process::ExitCode {
    stst::run_cli(&[("example/no-while", no_while)])
}
