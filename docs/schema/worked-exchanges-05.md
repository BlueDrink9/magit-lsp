# Worked exchanges (continued)

##### `rich-lifecycle.jsonl`

Frames recorded from a real `TestServer` run against a temporary repository; temporary paths are normalized to `/repo`. (continued)

Frames continue from the preceding part.

```jsonl
{"jsonrpc":"2.0","method":"view/render","params":{"mode":"interactive","text":["? dispatch  ctrl+t text  n/p section  s stage  u unstage  S/U all","Head: 694c754 main init","","Staged changes (0)","","Unstaged changes (1)","","Untracked files (0)","","Stashes (0)","","Unpushed (no upstream)","","Recent commits (1)","  694c754 init"],"version":2,"viewId":"v1"}}
{"jsonrpc":"2.0","method":"view/rendered","params":{"version":1,"viewId":"v1"}}
{"jsonrpc":"2.0","method":"view/rendered","params":{"version":2,"viewId":"v1"}}
{"id":3,"jsonrpc":"2.0","method":"view/key","params":{"cursor":{"column":0,"line":1},"editorMode":"normal","key":"S","version":2,"viewId":"v1"}}
{"jsonrpc":"2.0","method":"$/progress","params":{"token":"magit-lsp/mutation/1","value":{"kind":"end"}}}
{"id":"magit-lsp/outbound/2","jsonrpc":"2.0","method":"window/workDoneProgress/create","params":{"token":"magit-lsp/mutation/2"}}
{"id":"magit-lsp/outbound/2","jsonrpc":"2.0","result":null}
{"jsonrpc":"2.0","method":"$/progress","params":{"token":"magit-lsp/mutation/2","value":{"cancellable":true,"kind":"begin","message":"view/key","title":"Git"}}}
{"jsonrpc":"2.0","method":"$/progress","params":{"token":"magit-lsp/mutation/2","value":{"kind":"end"}}}
{"id":3,"jsonrpc":"2.0","result":{"effects":[]}}
{"jsonrpc":"2.0","method":"view/render","params":{"baseVersion":2,"cursor":{"column":0,"line":1},"edits":[{"endLine":6,"lines":["Staged changes (1)","","Unstaged changes (0)"],"startLine":3}],"mode":"interactive","version":3,"viewId":"v1"}}
{"jsonrpc":"2.0","method":"view/rendered","params":{"version":3,"viewId":"v1"}}
{"id":4,"jsonrpc":"2.0","method":"shutdown","params":null}
{"id":4,"jsonrpc":"2.0","result":null}
{"jsonrpc":"2.0","method":"exit","params":null}
```


