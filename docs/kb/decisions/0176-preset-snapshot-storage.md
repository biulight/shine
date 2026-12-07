# 0176 — Share immutable preset bytes and digests within each capture

An external preset root can contain large assets. Layered lookup and effective iteration share
each captured file. Base bytes remain available when an overlay shadows a path. The existing
byte-map accessor materializes its map on demand for callers that require that representation.

The complete preset digest is computed once per immutable snapshot. A new capture has its own
cache even when its paths match an earlier capture. Logical order, source layer, executable
intent, digest framing and all Plan approval and live-state checks retain their existing contracts.
Selected-code digests still use exactly the requested paths.
