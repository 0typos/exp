//! Snapshot tests of the `--json` output for the milestone acceptance
//! lines. Tier: fast. Snapshots are characterization baselines reviewed
//! by hand against explainshell.com on 2026-09-08; change them only when
//! the matcher intentionally changes what a span points at.

use crate::common;

use insta::assert_json_snapshot;

fn snapshot(name: &str, line: &str) {
    let mut ex = common::explainer();
    let explanation = ex.explain(line).expect("explain succeeds");
    insta::with_settings!({ description => line, omit_expression => true }, {
        assert_json_snapshot!(name, explanation, { ".footnotes[].source.path" => "[path]" });
    });
}

#[test]
fn m1_tar_grouped_shorts_with_trailing_argument() {
    snapshot("m1_tar", "tar -xzvf a.tgz");
}

#[test]
fn m1_rsync_long_options_and_operands() {
    snapshot("m1_rsync", "rsync -avz --delete src/ dst/");
}

#[test]
fn m1_grep_quoted_long_option_value() {
    snapshot("m1_grep", "grep -rn --include='*.rs' foo .");
}

#[test]
fn m2_find_exec_recurses_into_rm() {
    snapshot("m2_find_exec", r"find . -name '*.log' -exec rm {} \;");
}

#[test]
fn m2_sudo_xargs_wrapper_chain_with_redirect() {
    snapshot("m2_sudo_xargs", "sudo xargs -0 rm -f < list.txt");
}

#[test]
fn m2_git_subcommand_pipeline_and_redirect() {
    snapshot("m2_git_pipeline", "git log --oneline | head -n 5 > out.txt");
}
