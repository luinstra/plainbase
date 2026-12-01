#!/bin/sh
printf '%s\n' "$$" > "$HOME/group.pid"
sleep "$START_DELAY"
"$TEST_EXECUTABLE" --exact git_executor::tests::a_final_helper_completion_after_the_original_deadline_remains_a_timeout --nocapture
