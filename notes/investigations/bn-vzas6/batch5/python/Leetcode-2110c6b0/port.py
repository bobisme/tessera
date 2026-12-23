"""Port of fishercoder's solution to LeetCode 235."""

import unittest
from collections import deque
from collections.abc import Sequence
from dataclasses import dataclass
from itertools import zip_longest


@dataclass
class TreeNode:
    val: int
    left: TreeNode | None = None
    right: TreeNode | None = None


def lowest_common_ancestor(root: TreeNode | None, p: TreeNode, q: TreeNode) -> TreeNode | None:
    """Find the lowest common ancestor of p and q in a binary search tree."""
    while root is not None and root is not p and root is not q:
        if p.val < root.val > q.val:
            root = root.left
        elif p.val > root.val < q.val:
            root = root.right
        else:
            break
    return root


def construct_binary_tree(values: Sequence[int | None]) -> TreeNode:
    """Build a tree from its values in level order, with None for a missing child."""
    first, *rest = values
    if first is None:
        raise ValueError("the root needs a value")
    root = TreeNode(first)
    queue = deque([root])
    for left, right in zip_longest(rest[::2], rest[1::2]):
        node = queue.popleft()
        if left is not None:
            node.left = TreeNode(left)
            queue.append(node.left)
        if right is not None:
            node.right = TreeNode(right)
            queue.append(node.right)
    return root


class LowestCommonAncestorTest(unittest.TestCase):
    def test_1(self) -> None:
        root = construct_binary_tree([6, 2, 8, 0, 4, 7, 9, 3, 5])
        p = construct_binary_tree([2, 0, 4, 3, 5])
        q = construct_binary_tree([8, 7, 9])
        self.assertEqual(lowest_common_ancestor(root, p, q), root)

    def test_2(self) -> None:
        root = construct_binary_tree([6, 2, 8, 0, 4, 7, 9, 3, 5])
        p = construct_binary_tree([2, 0, 4, 3, 5])
        q = construct_binary_tree([4])
        self.assertEqual(lowest_common_ancestor(root, p, q), p)

    def test_3(self) -> None:
        root = construct_binary_tree([0, -1000000000, 1000000000])
        p = construct_binary_tree([-1000000000])
        q = construct_binary_tree([1000000000])
        self.assertEqual(lowest_common_ancestor(root, p, q), root)


if __name__ == "__main__":
    unittest.main()
