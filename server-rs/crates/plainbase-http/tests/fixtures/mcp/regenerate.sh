#!/bin/bash
# Run from any directory with JDK 25 and the pinned Gradle artifacts cached; no Gradle build is needed.
set -euo pipefail
fixture_dir=$(cd "$(dirname "$0")" && pwd)
repo_root=$(cd "$fixture_dir/../../../../../.." && pwd)
cache=${GRADLE_USER_HOME:-$HOME/.gradle}/caches/modules-2/files-2.1
artifacts=(
    "$cache"/org.jetbrains.kotlin/kotlin-compiler-embeddable/2.4.20/*/*.jar
    "$cache"/org.jetbrains.kotlin/kotlin-stdlib/2.4.20/*/*.jar
    "$cache"/org.jetbrains.kotlin/kotlin-script-runtime/2.4.20/*/*.jar
    "$cache"/org.jetbrains.kotlin/kotlin-reflect/2.4.10/*/*.jar
    "$cache"/org.jetbrains.kotlinx/kotlinx-coroutines-core-jvm/1.11.0/*/*.jar
    "$cache"/org.jetbrains.kotlinx/kotlinx-serialization-core-jvm/1.11.0/*/*.jar
    "$cache"/org.jetbrains.kotlinx/kotlinx-serialization-json-jvm/1.11.0/*/*.jar
    "$cache"/io.modelcontextprotocol/kotlin-sdk-core-jvm/0.15.0/*/*.jar
    "$cache"/org.jetbrains/annotations/24.0.1/*/*.jar
)
printf -v classpath '%s:' "${artifacts[@]}"
classpath=${classpath%:}
plugins=("$cache"/org.jetbrains.kotlin/kotlin-serialization-compiler-plugin-embeddable/2.4.20/*/*.jar)
classes="$repo_root/server-rs/target/mcp-oracle"
mkdir -p "$classes"
java -cp "$classpath" org.jetbrains.kotlin.cli.jvm.K2JVMCompiler \
    -no-stdlib -no-reflect -jvm-target 25 -classpath "$classpath" \
    -Xplugin="${plugins[0]}" -d "$classes" \
    "$repo_root/server/src/main/kotlin/com/plainbase/frameworks/mcp/McpTools.kt" \
    "$repo_root/server/src/main/kotlin/com/plainbase/frameworks/mcp/McpAmbiguousDtos.kt" \
    "$repo_root/server/src/main/kotlin/com/plainbase/frameworks/protocol/RestJson.kt"
java -cp "$classpath:$classes" "$fixture_dir/McpOracle.java" "$fixture_dir"
