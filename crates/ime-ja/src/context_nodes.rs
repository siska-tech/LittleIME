use super::{Node, NONE, RAW, UNREACHABLE};

// The 64 MiB lexicon cap and 17-byte minimum row give fewer than 2^22 rows.
// The ending scalar boundary is in 0..=256, requiring nine bits.
const TOKEN_MASK: u32 = (1 << 22) - 1;
const ENDPOINT: u32 = 1 << 31;

fn locator(node: Node) -> u32 {
    let token = if node.token == RAW {
        TOKEN_MASK
    } else {
        node.token
    };
    let kind = if node.start == node.end { ENDPOINT } else { 0 };
    token | (u32::from(node.end) << 22) | kind
}

fn decode(locator: u32, cost: i32) -> Node {
    let token = locator & TOKEN_MASK;
    Node {
        token: if token == TOKEN_MASK { RAW } else { token },
        cost,
        end: ((locator & !ENDPOINT) >> 22) as u16,
        ..Node::EMPTY
    }
}

/// Fixed lattice storage selectable independently of conversion policy.
pub trait LatticeSlot: private::Codec {}

pub(super) mod private {
    use super::Node;

    pub trait Codec: Copy {
        const PACKED: bool;
        const CACHED_CONTEXT: bool;
        const LINKS: bool;
        fn store(node: Node) -> Self;
        fn load(self) -> Node;
        fn solve(&mut self, cost: i32, previous: u16);
        fn end(self) -> u16;
        fn endpoint(self) -> bool;
    }
}
use private::Codec;

impl LatticeSlot for Node {}
impl Codec for Node {
    const PACKED: bool = false;
    const CACHED_CONTEXT: bool = true;
    const LINKS: bool = true;

    fn store(node: Node) -> Self {
        node
    }
    fn load(self) -> Node {
        self
    }
    fn solve(&mut self, cost: i32, previous: u16) {
        self.cost = cost;
        self.previous = previous;
    }
    fn end(self) -> u16 {
        self.end
    }
    fn endpoint(self) -> bool {
        self.start == self.end
    }
}

/// 16-byte exact slot. Caches the starting position and right context.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Node16 {
    key: u32,
    cost: i32,
    start: u16,
    right: u16,
    previous: u16,
    next: u16,
}

impl Node16 {
    /// Empty caller-owned storage.
    pub const EMPTY: Self = Self {
        key: ENDPOINT,
        cost: UNREACHABLE,
        start: 0,
        right: 0,
        previous: NONE,
        next: NONE,
    };
}

impl LatticeSlot for Node16 {}
impl Codec for Node16 {
    const PACKED: bool = true;
    const CACHED_CONTEXT: bool = true;
    const LINKS: bool = true;

    fn store(node: Node) -> Self {
        Self {
            key: locator(node),
            cost: node.cost,
            start: node.start,
            right: node.right,
            previous: node.previous,
            next: node.next,
        }
    }
    fn load(self) -> Node {
        Node {
            start: self.start,
            right: self.right,
            previous: self.previous,
            next: self.next,
            ..decode(self.key, self.cost)
        }
    }
    fn solve(&mut self, cost: i32, previous: u16) {
        self.cost = cost;
        self.previous = previous;
    }
    fn end(self) -> u16 {
        decode(self.key, self.cost).end
    }
    fn endpoint(self) -> bool {
        self.key & ENDPOINT != 0
    }
}

/// 12-byte exact slot. Derives span and contexts from the immutable lexicon.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Node12 {
    key: u32,
    cost: i32,
    previous: u16,
    next: u16,
}

impl Node12 {
    /// Empty caller-owned storage.
    pub const EMPTY: Self = Self {
        key: ENDPOINT,
        cost: UNREACHABLE,
        previous: NONE,
        next: NONE,
    };
}

impl LatticeSlot for Node12 {}
impl Codec for Node12 {
    const PACKED: bool = true;
    const CACHED_CONTEXT: bool = false;
    const LINKS: bool = true;

    fn store(node: Node) -> Self {
        Self {
            key: locator(node),
            cost: node.cost,
            previous: node.previous,
            next: node.next,
        }
    }
    fn load(self) -> Node {
        Node {
            previous: self.previous,
            next: self.next,
            ..decode(self.key, self.cost)
        }
    }
    fn solve(&mut self, cost: i32, previous: u16) {
        self.cost = cost;
        self.previous = previous;
    }
    fn end(self) -> u16 {
        decode(self.key, self.cost).end
    }
    fn endpoint(self) -> bool {
        self.key & ENDPOINT != 0
    }
}

/// 8-byte exact slot. Rescans ending lists and recalculates traceback links.
/// Every rescan is charged to the work limit.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Node8 {
    key: u32,
    cost: i32,
}

impl Node8 {
    /// Empty caller-owned storage.
    pub const EMPTY: Self = Self {
        key: ENDPOINT,
        cost: UNREACHABLE,
    };
}

impl LatticeSlot for Node8 {}
impl Codec for Node8 {
    const PACKED: bool = true;
    const CACHED_CONTEXT: bool = false;
    const LINKS: bool = false;

    fn store(node: Node) -> Self {
        Self {
            key: locator(node),
            cost: node.cost,
        }
    }
    fn load(self) -> Node {
        decode(self.key, self.cost)
    }
    fn solve(&mut self, cost: i32, _: u16) {
        self.cost = cost;
    }
    fn end(self) -> u16 {
        decode(self.key, self.cost).end
    }
    fn endpoint(self) -> bool {
        self.key & ENDPOINT != 0
    }
}

const _: [(); 16] = [(); core::mem::size_of::<Node16>()];
const _: [(); 12] = [(); core::mem::size_of::<Node12>()];
const _: [(); 8] = [(); core::mem::size_of::<Node8>()];
