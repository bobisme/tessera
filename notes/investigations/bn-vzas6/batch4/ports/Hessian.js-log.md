# BugsJS: Hessian.js, Express, Node-redis

13 bugs examined, 6 accepted. The walk stopped at the sixth, so Express 5 to 27 and Node-redis were not classified.

| Bug | Function | Result |
|---|---|---|
| Hessian.js-1 | `_writeObjectBegin` (v2 encoder) | Accepted. The fix also changed `_writeObject`, which is `size`: it calls `write`, the encoder for every type. With `writeInt` and `writeString` the accepted part is about 80 lines of code, the limit. |
| Hessian.js-2 | `readObject` (v1), `_readMap` (v2) | `size`: they call `read`, the whole decoder. |
| Hessian.js-3 | `writeArray` (v1) | `size`: calls `write`, the whole encoder. |
| Hessian.js-4 | `writeObject` (v1) | `size`: calls `write`, the whole encoder. |
| Hessian.js-5 | `writeInt`, `writeLong` (v2) | Accepted. |
| Hessian.js-6 | `readObject` (v1 and v2) | `size`: calls `read`, the whole decoder. |
| Hessian.js-7 | `writeObject` (v1) | `size`: calls `write`, the whole encoder. |
| Hessian.js-8 | `handleLong` | Accepted. |
| Hessian.js-9 | `readObject` (v1) | `size`: calls `read`, the whole decoder. |
| Express-1 | `appendMethods` | Accepted. |
| Express-2 | `protocol` | Accepted. |
| Express-3 | `res.format` | `effects`: sets response headers and calls the handlers. |
| Express-4 | `subdomains` | Accepted. |

Counts: 6 accepted, 6 `size`, 1 `effects`, 0 `library`, 0 `language`.

No skipped bug was attempted in Tessera, because none was skipped for `language`.
