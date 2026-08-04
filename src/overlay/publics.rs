// SPDX-License-Identifier: MIT OR Apache-2.0

// Copyright (c) 2026-present ConicMC Project Developers
/// Well-known public EasyTier rendezvous nodes. The room code is accepted for
/// forward compatibility but currently unused when selecting nodes.
pub fn fetch_public_nodes(_room_code: &str, mut extra: Vec<String>) -> Vec<String> {
    extra.extend(
        [
            "tcp://public.easytier.top:11010",
            "tcp://public2.easytier.cn:54321",
            "https://etnode.zkitefly.eu.org/node1",
            "https://etnode.zkitefly.eu.org/node2",
        ]
        .map(String::from),
    );
    extra
}
