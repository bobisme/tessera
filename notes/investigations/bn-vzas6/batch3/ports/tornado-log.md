# BugsInPy: tornado, fastapi, spacy

29 bugs examined, in ID order. Stopped at the sixth accepted port.

| Bug | Function | Decision |
|---|---|---|
| tornado-1 | `WebSocketHandler.set_nodelay` | `effects`: sets an option on a socket |
| tornado-2 | `HTTP1Connection.write_headers` | `effects`: writes to a stream |
| tornado-3 | `AsyncHTTPClient.close` | `effects`: changes a shared cache of clients |
| tornado-4 | `StaticFileHandler.get` | `effects`: serves a file. The changed range calculation is pure, but it is not a function of its own |
| tornado-5 | `PeriodicCallback._update_next` | accepted |
| tornado-6 | `BaseAsyncIOLoop.initialize`, `close` | `effects`: event loops |
| tornado-7 | `IOLoop.run_in_executor` | `effects`: threads |
| tornado-8 | `WebSocketProtocol13.accept_connection` | `effects`: network |
| tornado-9 | `url_concat` | `size`: about 40 lines, plus `urlparse`, `parse_qsl`, `urlencode`, `urlunparse` and their helpers in `urllib.parse`, over 300 lines |
| tornado-10 | `RequestHandler.finish`, `_break_cycles` | `effects`: object lifetime of a connection |
| tornado-11 | `HTTP1Connection._read_body` | `effects`: reads a stream |
| tornado-12 | `FacebookGraphMixin._on_access_token`, `facebook_request` | `effects`: network |
| tornado-13 | `HTTP1Connection._can_keep_alive` | accepted |
| tornado-14 | `IOLoop.initialize` | `effects`: the current loop of a thread |
| tornado-15 | `StaticFileHandler.validate_absolute_path` | `effects`: asks the file system |
| tornado-16 | `WaitIterator.__init__`, `next` | `effects`: futures and garbage collection |
| fastapi-1 | `jsonable_encoder`, and the route methods that pass its options | `size`: about 135 lines, plus pydantic |
| fastapi-2 | `APIRouter.add_api_websocket_route` | `effects`: changes the routes of a router |
| fastapi-3 | `_prepare_response_content` (added by the fix, called from `serialize_response`) | accepted |
| fastapi-4 | `get_openapi_path` | `size`: about 115 lines before its helpers |
| fastapi-5 | `create_cloned_field` | `library`: builds pydantic classes at run time |
| fastapi-6 | `request_body_to_args` | `effects`: awaits uploaded files |
| fastapi-7 | `request_validation_exception_handler` | `library`: only passes pydantic errors to a Starlette response |
| fastapi-8 | `APIRouter.add_api_route`, `include_router` | `effects`: changes the routes of a router |
| fastapi-9 | `get_body_field` | `library`: builds a pydantic class at run time |
| fastapi-10 | `serialize_response` | `library`: pydantic validation |
| fastapi-11 | `is_scalar_field` | accepted |
| fastapi-12 | `HTTPBearer.__call__` | accepted, third for fastapi |
| spacy-1 | `add_codes` | accepted, sixth in total |

Accepted 6. Skipped 23: `effects` 16, `library` 4, `size` 3, `language` 0.
