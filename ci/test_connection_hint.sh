#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
build="$(mktemp -d)"
trap 'rm -rf "$build"' EXIT
java -m jdk.compiler/com.sun.tools.javac.Main -d "$build" \
  app/src/main/java/com/amurcanov/tgwsproxy/ProxyConnectionHint.java ci/ConnectionHintTest.java
java -cp "$build" com.amurcanov.tgwsproxy.ConnectionHintTest
