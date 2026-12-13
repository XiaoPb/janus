"""Run only explicitly reviewed UI Mock tests; no workspace/device discovery."""
import os
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
# Renames must be reviewed, not silently mapped to substring matches.
LIB = {
    "components::app_icon::tests": [
        "construct_controls_at_supported_sizes_and_contrasts",
        "uncolored_shell_glyphs_bind_the_visible_parent_ink",
        "gpui_masks_have_ink_and_negative_space_at_shell_sizes",
        "every_semantic_key_resolves_to_the_exact_offline_file",
    ],
    "pages::connect::mock_tests": [
        "compose_gestures_do_not_submit_newlines_or_ime",
        "frozen_log_is_stable_during_eviction",
        "open_cancel_late_success",
        "recording_partial_and_reconnect",
        "route_constraints_and_config_generation",
        "send_format_epoch_and_isolation",
    ],
    "pages::plot::memory::tests": [
        "csv_preview_transaction",
        "live_revision_race",
        "offset_atomic_and_scoped",
        "playback_requires_real_time_and_respects_pause_loop_and_stop",
        "raw_window_not_decimated",
        "visibility_does_not_release_slot",
    ],
    "pages::settings::preferences::tests": [
        "diagnostics_are_allowlisted",
        "settings_draft_isolation",
    ],
    "pages::tools::jobs::tests": [
        "task_cancellation_checks_safe_point",
        "tool_vectors_and_replay_gate",
    ],
}
CONTRACTS = [
    "module_entry_and_glyph_stay_paired_in_both_languages",
    "stale_selection_and_duplicate_names_do_not_alias_the_pinned_entry",
    "collapsed_rail_ignores_drag_and_preserves_custom_width",
    "hex_input_is_byte_exact_and_bad_digits_are_not_sendable",
]


def suite(target, names):
    if not names or len(names) != len(set(names)):
        sys.exit("invalid empty or duplicate UI test selection")
    cargo = ["cargo", "test", "--offline", "--locked", "-p", "janus-ui", *target, "--"]
    proc = subprocess.run([*cargo, "--exact", "--format", "pretty", "--color", "never", *names],
                          cwd=ROOT, env=dict(os.environ, JANUS_BACKEND="mock"),
                          stdout=subprocess.PIPE, text=True, encoding="utf8", errors="replace")
    print(proc.stdout)
    passed = re.findall(r"^test (\S+) \.\.\. ok$", proc.stdout, re.MULTILINE)
    if proc.returncode or sorted(passed) != sorted(names):
        sys.exit(f"UI gate failed: missing/ignored/failed tests {sorted(set(names)-set(passed))}")


if __name__ == "__main__":
    suite(["--lib"], [f"{group}::{test}" for group, tests in LIB.items() for test in tests])
    suite(["--test", "ui_contracts"], CONTRACTS)
