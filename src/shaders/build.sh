#!/bin/sh
# Compiles the shaders. The results are kept with the sources: building a game does not need glslc.
cd "$(dirname "$0")" && for f in draw.comp flow.comp search.comp show.vert show.frag stage.frag; do glslc -O --target-env=vulkan1.3 $f -o $f.spv || exit 1; done
