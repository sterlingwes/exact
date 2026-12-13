#if os(iOS) || os(tvOS)
import UIKit

/// A replacement that rebuilds the tree (UIKit's, which never reuses views
/// across plans) would put every plain scroller back at its origin. The
/// offsets of the scrollers named by an `id` are read before the old tree
/// goes and carried onto the new tree's scroller of the same `id`, as a
/// carried position (`retainScrollPosition`): clamped to the new content, and
/// given up when the reader scrolls first or the plan writes its own. A
/// native list keeps its own reading window (the runner's list carry), and an
/// `id` two scrollers share is carried to neither.
extension Presenter {
    /// The logical offset of each plain scroller with an `id` of its own.
    func scrollOffsetsById() -> [String: CGPoint] {
        var offsets: [String: CGPoint] = [:], shared: Set<String> = []
        for id in scrollers {
            guard let node = views[id], node.extras?.nativeScrollView == nil, let scroll = node.scroll,
                  let name = node.props["id"], !name.isEmpty else { continue }
            let offset = node.hiddenScroll ?? CGPoint(x: scroll.contentOffset.x + node.scrollLeftInset(scroll),
                                                      y: scroll.contentOffset.y + node.scrollTopInset(scroll))
            if offsets.updateValue(offset, forKey: name) != nil { shared.insert(name) }
        }
        shared.forEach { offsets.removeValue(forKey: $0) }
        return offsets.filter { $0.value != .zero }
    }

    /// Carry `offsets` onto the scrollers of the same `id` in the tree now presented.
    func carryScrollOffsets(_ offsets: [String: CGPoint]) {
        guard !offsets.isEmpty else { return }
        for id in scrollers {
            guard let node = views[id], node.extras?.nativeScrollView == nil, node.scroll != nil,
                  let name = node.props["id"], let offset = offsets[name],
                  node.pendingScrollTop == nil, node.pendingScrollLeft == nil else { continue }
            node.pendingScrollTop = Double(offset.y)
            node.pendingScrollLeft = Double(offset.x)
            // After the setters, which mark a position as authored.
            node.more.pendingScrollTransfer = true
            pendingScrolls.insert(id)
        }
        writeCarriedScrolls()
    }
}
#endif
