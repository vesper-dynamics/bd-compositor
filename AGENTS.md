# Contributor guidance

Keep protocol handlers, input, rendering, and state separate. Prefer Smithay's existing primitives over new dependencies. Never alter a running desktop session, activate DRM, or start applications implicitly. Use private protocol tests; graphical tests must opt into the nested backend. Preserve the split between compositor surface mechanics, desktop presentation, collaboration history, and context compaction.
