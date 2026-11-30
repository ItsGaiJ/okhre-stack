<?php
// SPDX-License-Identifier: GPL-3.0-or-later
// The internal-API-call scenario: this request waits on a second request to
// the same site, which needs another idle pool member to answer it.
// 127.0.0.1, not localhost: Windows may try ::1 first, where nginx does not
// listen, and a refused connect there can cost about a second.
$url = 'http://127.0.0.1:' . $_SERVER['SERVER_PORT'] . '/hello.php';
$inner = @file_get_contents($url, false, stream_context_create([
    'http' => ['timeout' => 60],
]));
if ($inner === false) {
    http_response_code(502);
    echo getmypid(), ' -';
    exit;
}
echo getmypid(), ' ', $inner;
