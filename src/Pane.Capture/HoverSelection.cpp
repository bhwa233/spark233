#include "HoverSelection.h"
#include <include/Ling.h>
// oleacc.h must be included before UIAutomation.h to avoid ITextProvider redefinition.
#include <oleacc.h>
#include <UIAutomation.h>
#include <dwmapi.h>
#include <algorithm>
#include <atomic>
#include <condition_variable>
#include <cstdint>
#include <memory>
#include <mutex>
#include <optional>
#include <string_view>
#include <thread>
#include <unordered_map>
#include <vector>

using Microsoft::WRL::ComPtr;

namespace
{
// User requirement: ignore tiny/noisy elements smaller than 4px in either dimension.
constexpr LONG kMinElementSize = 4;

bool rectValid(const RECT& r)
{
    return r.right > r.left && r.bottom > r.top;
}

bool rectSelectable(const RECT& r)
{
    return (r.right - r.left) >= kMinElementSize && (r.bottom - r.top) >= kMinElementSize;
}

int64_t rectArea(const RECT& r)
{
    if (!rectValid(r)) return 0;
    return int64_t(r.right - r.left) * int64_t(r.bottom - r.top);
}

bool rectContainsRect(const RECT& outer, const RECT& inner)
{
    return inner.left >= outer.left && inner.top >= outer.top &&
        inner.right <= outer.right && inner.bottom <= outer.bottom;
}

RECT intersectRect(const RECT& a, const RECT& b)
{
    RECT out{};
    if (!IntersectRect(&out, &a, &b)) return {};
    return out;
}

RECT monitorRectAt(POINT screen, const RECT& fallback)
{
    HMONITOR mon = MonitorFromPoint(screen, MONITOR_DEFAULTTONEAREST);
    MONITORINFO info{sizeof(MONITORINFO)};
    if (mon && GetMonitorInfoW(mon, &info) && rectValid(info.rcMonitor)) {
        RECT clipped = intersectRect(info.rcMonitor, fallback);
        if (rectValid(clipped)) return clipped;
        return info.rcMonitor;
    }
    return fallback;
}

bool windowBounds(HWND hwnd, RECT& out)
{
    if (!hwnd) return false;
    if (SUCCEEDED(DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, &out, sizeof(out))) && rectSelectable(out))
        return true;
    return GetWindowRect(hwnd, &out) && rectSelectable(out);
}

bool isDesktopHostClass(HWND hwnd)
{
    wchar_t className[256]{};
    const int len = GetClassNameW(hwnd, className, ARRAYSIZE(className));
    if (len <= 0) return false;
    const std::wstring_view name(className, static_cast<size_t>(len));
    return name == L"Progman" || name == L"WorkerW";
}

bool isOwnProcessWindow(HWND hwnd)
{
    DWORD pid{};
    GetWindowThreadProcessId(hwnd, &pid);
    return pid != 0 && pid == GetCurrentProcessId();
}

bool isTransparentOverlay(HWND hwnd)
{
    const LONG_PTR exStyle = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
    if ((exStyle & WS_EX_TRANSPARENT) != 0) return true;
    if ((exStyle & WS_EX_LAYERED) != 0) {
        BYTE alpha{};
        DWORD flags{};
        if (GetLayeredWindowAttributes(hwnd, nullptr, &alpha, &flags) &&
            (flags & LWA_ALPHA) != 0 && alpha == 0)
            return true;
    }
    return false;
}

// Used only to decide whether to try a deeper child HWND or MSAA fallback when UIA stops at a full-page box.
bool isPageLevelRect(const RECT& rect, const RECT& refBase)
{
    if (!rectValid(rect) || !rectValid(refBase)) return false;
    return (rect.right - rect.left) >= (refBase.right - refBase.left) * 4 / 5 &&
        (rect.bottom - rect.top) >= (refBase.bottom - refBase.top) * 4 / 5;
}

bool isStructuralControlType(CONTROLTYPEID ct)
{
    return ct == UIA_PaneControlTypeId || ct == UIA_GroupControlTypeId;
}

bool isContainerControlType(CONTROLTYPEID ct)
{
    return ct == UIA_PaneControlTypeId || ct == UIA_GroupControlTypeId ||
        ct == UIA_CustomControlTypeId || ct == UIA_WindowControlTypeId ||
        ct == UIA_DocumentControlTypeId;
}

struct ChildWin
{
    HWND hwnd{};
    RECT rect{};
    int depth{};
};

struct DrillNode
{
    ComPtr<IUIAutomationElement> element;
    ComPtr<IUIAutomationElementArray> pending;
    int pendingNext{};
    int pendingTotal{};
    RECT rect{};
    int parent{-1};
    bool hasBounds{};
    bool selectable{};
    bool structural{};
    bool container{};
    bool fetched{};
    bool expanded{};
    bool failed{};
    std::vector<int> children;
};

struct DrillTree
{
    HWND anchor{};
    RECT bounds{};
    std::vector<DrillNode> nodes;
};

bool expandNode(
    DrillTree& tree,
    int index,
    IUIAutomationCacheRequest* cache,
    const std::atomic_uint64_t& latestSeq,
    uint64_t seq)
{
    if (index < 0 || index >= static_cast<int>(tree.nodes.size())) return false;
    if (tree.nodes[index].expanded) return true;
    if (tree.nodes[index].failed || !tree.nodes[index].element) return false;

    if (!tree.nodes[index].fetched) {
        ComPtr<IUIAutomationElement> holder;
        HRESULT hr = S_OK;
        if (index == 0) {
            holder = tree.nodes[0].element;
        } else {
            hr = tree.nodes[index].element->BuildUpdatedCache(cache, &holder);
        }
        ComPtr<IUIAutomationElementArray> children;
        if (SUCCEEDED(hr) && holder) hr = holder->GetCachedChildren(&children);
        if (FAILED(hr) || !holder) {
            tree.nodes[index].failed = true;
            return false;
        }
        tree.nodes[index].pending = children;
        tree.nodes[index].pendingNext = 0;
        tree.nodes[index].pendingTotal = 0;
        if (children) {
            int count{};
            if (SUCCEEDED(children->get_Length(&count)) && count > 0)
                tree.nodes[index].pendingTotal = count;
        }
        tree.nodes[index].fetched = true;
    }

    auto* arr = tree.nodes[index].pending.Get();
    while (tree.nodes[index].pendingNext < tree.nodes[index].pendingTotal) {
        if ((tree.nodes[index].pendingNext & 0x3F) == 0 &&
            latestSeq.load(std::memory_order_relaxed) != seq)
            return false;

        const int i = tree.nodes[index].pendingNext++;
        ComPtr<IUIAutomationElement> child;
        if (!arr || FAILED(arr->GetElement(i, &child)) || !child) continue;

        BOOL offscreen = FALSE;
        const HRESULT ohr = child->get_CachedIsOffscreen(&offscreen);
        RECT bounds{};
        const HRESULT bhr = child->get_CachedBoundingRectangle(&bounds);
        CONTROLTYPEID ct{};
        const HRESULT chr = child->get_CachedControlType(&ct);
        const bool container = SUCCEEDED(chr) && isContainerControlType(ct);
        const bool structural = SUCCEEDED(chr) && isStructuralControlType(ct);

        RECT clipped{};
        const bool hasBounds = SUCCEEDED(bhr) && IntersectRect(&clipped, &bounds, &tree.bounds);
        const bool selectable = hasBounds && !(SUCCEEDED(ohr) && offscreen) && rectSelectable(clipped);

        // Non-container leaf elements that are offscreen or < 4px cannot host visible controls.
        if (!selectable && !container) continue;

        DrillNode node;
        node.element = std::move(child);
        node.rect = hasBounds ? clipped : RECT{};
        node.parent = index;
        node.hasBounds = hasBounds;
        node.selectable = selectable;
        node.structural = structural;
        node.container = container;
        const int selfIdx = static_cast<int>(tree.nodes.size());
        tree.nodes.push_back(std::move(node));
        tree.nodes[index].children.push_back(selfIdx);
    }

    tree.nodes[index].pending.Reset();
    tree.nodes[index].expanded = true;
    return true;
}

std::vector<RECT> buildPathOuterToInner(const DrillTree& tree, int leafIdx, POINT pt)
{
    std::vector<RECT> reversed;
    for (int i = leafIdx; i >= 0 && i < static_cast<int>(tree.nodes.size()); i = tree.nodes[i].parent) {
        const auto& node = tree.nodes[i];
        if (!node.selectable || !node.hasBounds || !PtInRect(&node.rect, pt)) continue;
        if (!reversed.empty() && EqualRect(&reversed.back(), &node.rect)) continue;
        reversed.push_back(node.rect);
    }
    std::reverse(reversed.begin(), reversed.end());
    return reversed;
}

bool walkTree(
    DrillTree& tree,
    POINT pt,
    IUIAutomationCacheRequest* cache,
    const std::atomic_uint64_t& latestSeq,
    uint64_t seq,
    std::vector<RECT>& outPath)
{
    outPath.clear();
    if (tree.nodes.empty()) return false;

    std::vector<uint8_t> visited(tree.nodes.size(), 0);
    int cur = 0;
    int bestSelectable = tree.nodes[0].selectable && PtInRect(&tree.nodes[0].rect, pt) ? 0 : -1;
    visited[0] = 1;

    while (latestSeq.load(std::memory_order_relaxed) == seq) {
        if (!expandNode(tree, cur, cache, latestSeq, seq)) break;
        if (visited.size() < tree.nodes.size()) visited.resize(tree.nodes.size(), 0);

        // Z-order foreground first: pick the last unvisited child whose bounds contain pt.
        int next = -1;
        const auto& children = tree.nodes[cur].children;
        for (int i = static_cast<int>(children.size()) - 1; i >= 0; --i) {
            const int ci = children[i];
            if (visited[ci]) continue;
            const auto& cn = tree.nodes[ci];
            if (cn.hasBounds && PtInRect(&cn.rect, pt)) {
                next = ci;
                break;
            }
        }
        // If no bounded child matches, probe unvisited unbounded/offscreen containers that may wrap real controls.
        if (next < 0) {
            for (int i = static_cast<int>(children.size()) - 1; i >= 0; --i) {
                const int ci = children[i];
                if (visited[ci]) continue;
                const auto& cn = tree.nodes[ci];
                if (!cn.hasBounds && cn.container) {
                    next = ci;
                    break;
                }
            }
        }

        if (next >= 0) {
            visited[next] = 1;
            if (tree.nodes[next].selectable && PtInRect(&tree.nodes[next].rect, pt))
                bestSelectable = next;
            cur = next;
            continue;
        }

        // Backtrack only through unbounded containers or same-bounds structural wrappers (e.g. Chromium panes).
        int backtrack = -1;
        while (cur > 0) {
            const auto& node = tree.nodes[cur];
            const int parent = node.parent;
            if (parent < 0) break;
            const bool canPassThrough = (!node.selectable && node.container) ||
                (node.structural && node.hasBounds && tree.nodes[parent].hasBounds &&
                    EqualRect(&tree.nodes[parent].rect, &node.rect));
            if (!canPassThrough) break;
            cur = parent;
            backtrack = cur;
            break;
        }
        if (backtrack < 0) break;
    }

    if (bestSelectable < 0) return false;
    outPath = buildPathOuterToInner(tree, bestSelectable, pt);
    return !outPath.empty();
}

RECT msaaHitAt(HWND hwnd, POINT pt)
{
    if (!hwnd || !IsWindow(hwnd)) return {};
    ComPtr<IAccessible> cur;
    if (FAILED(AccessibleObjectFromWindow(hwnd, OBJID_CLIENT, IID_PPV_ARGS(&cur))) || !cur)
        return {};

    VARIANT self{};
    VariantInit(&self);
    self.vt = VT_I4;
    self.lVal = CHILDID_SELF;

    RECT best{};
    auto accept = [&](long l, long t, long w, long h) {
        if (w < kMinElementSize || h < kMinElementSize) return false;
        const RECT r{l, t, l + w, t + h};
        if (!PtInRect(&r, pt)) return false;
        if (!rectValid(best) || rectArea(r) < rectArea(best)) {
            best = r;
            return true;
        }
        return false;
    };

    for (;;) {
        VARIANT hit{};
        VariantInit(&hit);
        const HRESULT hr = cur->accHitTest(pt.x, pt.y, &hit);
        if (FAILED(hr)) {
            VariantClear(&hit);
            break;
        }
        if (hit.vt == VT_DISPATCH && hit.pdispVal) {
            ComPtr<IAccessible> sub;
            const HRESULT qhr = hit.pdispVal->QueryInterface(IID_PPV_ARGS(&sub));
            VariantClear(&hit);
            if (FAILED(qhr) || !sub) break;
            ComPtr<IUnknown> curId, subId;
            cur->QueryInterface(IID_PPV_ARGS(&curId));
            sub->QueryInterface(IID_PPV_ARGS(&subId));
            if (curId && subId && curId.Get() == subId.Get()) break;

            long l = 0, t = 0, w = 0, h = 0;
            const bool narrowed = SUCCEEDED(sub->accLocation(&l, &t, &w, &h, self)) && accept(l, t, w, h);
            if (!narrowed) break;
            cur = std::move(sub);
            continue;
        }
        if (hit.vt == VT_I4) {
            if (hit.lVal == CHILDID_SELF) {
                long l = 0, t = 0, w = 0, h = 0;
                if (SUCCEEDED(cur->accLocation(&l, &t, &w, &h, self))) accept(l, t, w, h);
            } else {
                long l = 0, t = 0, w = 0, h = 0;
                if (SUCCEEDED(cur->accLocation(&l, &t, &w, &h, hit))) {
                    accept(l, t, w, h);
                } else {
                    ComPtr<IDispatch> disp;
                    if (SUCCEEDED(cur->get_accChild(hit, &disp)) && disp) {
                        ComPtr<IAccessible> childAcc;
                        if (SUCCEEDED(disp.As(&childAcc)) && childAcc) {
                            long l2 = 0, t2 = 0, w2 = 0, h2 = 0;
                            if (SUCCEEDED(childAcc->accLocation(&l2, &t2, &w2, &h2, self)))
                                accept(l2, t2, w2, h2);
                        }
                    }
                }
            }
        }
        VariantClear(&hit);
        break;
    }

    VariantClear(&self);
    return best;
}

HWND findDesktopIconListView(POINT pt)
{
    struct Context { POINT pt; HWND hit{}; } ctx{pt, nullptr};
    EnumWindows([](HWND top, LPARAM lp) -> BOOL {
        auto& c = *reinterpret_cast<Context*>(lp);
        if (!IsWindowVisible(top) || IsIconic(top) || !isDesktopHostClass(top)) return TRUE;
        RECT tr{};
        if (!GetWindowRect(top, &tr) || !PtInRect(&tr, c.pt)) return TRUE;
        EnumChildWindows(top, [](HWND child, LPARAM lp2) -> BOOL {
            auto& c2 = *reinterpret_cast<Context*>(lp2);
            if (!IsWindowVisible(child)) return TRUE;
            wchar_t cls[256]{};
            const int len = GetClassNameW(child, cls, ARRAYSIZE(cls));
            if (len <= 0 || std::wstring_view(cls, static_cast<size_t>(len)) != L"SysListView32")
                return TRUE;
            RECT cr{};
            if (!GetWindowRect(child, &cr) || !PtInRect(&cr, c2.pt)) return TRUE;
            c2.hit = child;
            return FALSE;
        }, reinterpret_cast<LPARAM>(&c));
        return c.hit ? FALSE : TRUE;
    }, reinterpret_cast<LPARAM>(&ctx));
    return ctx.hit;
}

std::vector<RECT> scanDesktopIconItems(
    IUIAutomation* client,
    IUIAutomationCacheRequest* cache,
    HWND list)
{
    std::vector<RECT> rects;
    if (!client || !list) return rects;
    ComPtr<IUIAutomationElement> root;
    if (FAILED(client->ElementFromHandleBuildCache(list, cache, &root)) || !root) return rects;

    ComPtr<IUIAutomationTreeWalker> walker;
    if (FAILED(client->get_ControlViewWalker(&walker)) || !walker) return rects;

    ComPtr<IUIAutomationElement> child;
    if (FAILED(walker->GetFirstChildElementBuildCache(root.Get(), cache, &child))) return rects;
    while (child) {
        RECT cr{};
        if (SUCCEEDED(child->get_CachedBoundingRectangle(&cr)) && rectSelectable(cr))
            rects.push_back(cr);
        ComPtr<IUIAutomationElement> next;
        walker->GetNextSiblingElementBuildCache(child.Get(), cache, &next);
        child = std::move(next);
    }
    return rects;
}

std::vector<RECT> clipAndDedupePath(const std::vector<RECT>& raw, const RECT& clipBounds, POINT pt)
{
    std::vector<RECT> out;
    out.reserve(raw.size());
    for (const RECT& r : raw) {
        const RECT c = intersectRect(r, clipBounds);
        if (!rectSelectable(c) || !PtInRect(&c, pt)) continue;
        if (!out.empty() && EqualRect(&out.back(), &c)) continue;
        out.push_back(c);
    }
    if (out.empty() && rectValid(clipBounds)) out.push_back(clipBounds);
    return out;
}
} // namespace

struct HoverSelection::State
{
    struct Window { HWND hwnd; RECT bounds; };
    struct Query
    {
        HWND hwnd{};
        RECT bounds{};
        POINT point{};
        uint64_t sequence{};
        std::optional<RECT> descendFrom;
    };

    RECT desktop{};
    std::function<void(RECT)> show;
    winrt::Windows::System::DispatcherQueue dispatcher;
    std::vector<Window> windows;
    std::vector<RECT> path;
    size_t level{};
    bool hasHover{};
    HWND hoveredHwnd{};
    RECT hoveredBounds{};
    POINT point{};
    bool locked{};

    std::mutex gate;
    std::condition_variable wake;
    std::optional<Query> pending;
    std::atomic_uint64_t sequence{};
    bool stopping{};

    State(RECT desktop, std::function<void(RECT)> show)
        : desktop(desktop), show(std::move(show)), dispatcher(Ling::App::get()->dq)
    {
        struct Snapshot { RECT desktop; std::vector<Window>& windows; } snapshot{desktop, windows};
        EnumWindows([](HWND hwnd, LPARAM context) -> BOOL {
            auto& snap = *reinterpret_cast<Snapshot*>(context);
            if (!IsWindowVisible(hwnd) || IsIconic(hwnd) || hwnd == GetShellWindow()) return TRUE;
            if (isOwnProcessWindow(hwnd) || isDesktopHostClass(hwnd) || isTransparentOverlay(hwnd))
                return TRUE;
            BOOL cloaked{};
            DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &cloaked, sizeof(cloaked));
            if (cloaked) return TRUE;
            RECT frame{};
            if (!windowBounds(hwnd, frame)) return TRUE;
            const RECT bounds = intersectRect(frame, snap.desktop);
            if (rectSelectable(bounds)) snap.windows.push_back({hwnd, bounds});
            return TRUE;
        }, reinterpret_cast<LPARAM>(&snapshot));
    }

    void request(HWND hwnd, RECT bounds, POINT screen, std::optional<RECT> descendFrom = {})
    {
        {
            std::scoped_lock lock(gate);
            pending = Query{hwnd, bounds, screen, ++sequence, descendFrom};
        }
        wake.notify_one();
    }

    void cancel()
    {
        std::scoped_lock lock(gate);
        ++sequence;
        pending.reset();
    }

    static void run(std::shared_ptr<State> self);
};

void HoverSelection::State::run(std::shared_ptr<State> self)
{
    if (FAILED(CoInitializeEx(nullptr, COINIT_MULTITHREADED))) return;
    {
        ComPtr<IUIAutomation> client;
        ComPtr<IUIAutomationCondition> condition;
        ComPtr<IUIAutomationCacheRequest> cache;

        // Session-scoped caches owned exclusively by this worker thread.
        std::unordered_map<HWND, std::unique_ptr<DrillTree>> drillTrees;
        std::unordered_map<HWND, std::vector<ChildWin>> childWinCache;
        std::unordered_map<HWND, std::vector<RECT>> desktopIconCache;

        const auto getTree = [&](HWND anchor, RECT bounds) -> DrillTree* {
            if (!client || !cache || !anchor || !rectValid(bounds)) return nullptr;
            auto it = drillTrees.find(anchor);
            if (it != drillTrees.end()) return it->second.get();

            ComPtr<IUIAutomationElement> root;
            if (FAILED(client->ElementFromHandleBuildCache(anchor, cache.Get(), &root)) || !root)
                return nullptr;

            auto tree = std::make_unique<DrillTree>();
            tree->anchor = anchor;
            tree->bounds = bounds;
            DrillNode rn;
            rn.element = std::move(root);
            rn.rect = bounds;
            rn.hasBounds = true;
            rn.selectable = rectSelectable(bounds);
            rn.container = true;
            tree->nodes.push_back(std::move(rn));
            auto* ptr = tree.get();
            drillTrees.emplace(anchor, std::move(tree));
            return ptr;
        };

        const auto anchorChildAt = [&](HWND topHwnd, POINT pt) -> HWND {
            auto it = childWinCache.find(topHwnd);
            if (it == childWinCache.end()) {
                std::vector<ChildWin> list;
                struct Ctx { HWND top; std::vector<ChildWin>* out; } ctx{topHwnd, &list};
                EnumChildWindows(topHwnd, [](HWND child, LPARAM lp) -> BOOL {
                    auto& c = *reinterpret_cast<Ctx*>(lp);
                    if (!IsWindowVisible(child)) return TRUE;
                    RECT r{};
                    if (!GetWindowRect(child, &r) || !rectSelectable(r)) return TRUE;
                    int depth = 0;
                    for (HWND up = GetParent(child); up && up != c.top; up = GetParent(up)) ++depth;
                    c.out->push_back(ChildWin{child, r, depth});
                    return TRUE;
                }, reinterpret_cast<LPARAM>(&ctx));
                it = childWinCache.emplace(topHwnd, std::move(list)).first;
            }
            HWND best = topHwnd;
            int bestDepth = -1;
            int64_t bestArea = 0;
            for (const auto& c : it->second) {
                if (!PtInRect(&c.rect, pt)) continue;
                const int64_t a = rectArea(c.rect);
                if (c.depth > bestDepth || (c.depth == bestDepth && a < bestArea)) {
                    bestDepth = c.depth;
                    bestArea = a;
                    best = c.hwnd;
                }
            }
            return best;
        };

        if (SUCCEEDED(CoCreateInstance(__uuidof(CUIAutomation8), nullptr, CLSCTX_INPROC_SERVER, IID_PPV_ARGS(&client))) &&
            SUCCEEDED(client->get_ControlViewCondition(&condition)) &&
            SUCCEEDED(client->CreateCacheRequest(&cache)) &&
            SUCCEEDED(cache->put_TreeFilter(condition.Get())) &&
            SUCCEEDED(cache->put_TreeScope(static_cast<TreeScope>(TreeScope_Element | TreeScope_Children))) &&
            SUCCEEDED(cache->put_AutomationElementMode(AutomationElementMode_Full)) &&
            SUCCEEDED(cache->AddProperty(UIA_BoundingRectanglePropertyId)) &&
            SUCCEEDED(cache->AddProperty(UIA_IsOffscreenPropertyId)) &&
            SUCCEEDED(cache->AddProperty(UIA_ControlTypePropertyId))) {

            for (;;) {
                Query query;
                {
                    std::unique_lock lock(self->gate);
                    self->wake.wait(lock, [&] { return self->stopping || self->pending.has_value(); });
                    if (self->stopping) break;
                    query = *self->pending;
                    self->pending.reset();
                }

                const RECT monitorClip = monitorRectAt(query.point, self->desktop);
                std::vector<RECT> resultPath;

                if (!query.hwnd) {
                    // Desktop fallback: hit individual SysListView32 icon item, or whole monitor on blank desktop.
                    resultPath.push_back(monitorClip);
                    if (const HWND list = findDesktopIconListView(query.point)) {
                        auto it = desktopIconCache.find(list);
                        if (it == desktopIconCache.end()) {
                            it = desktopIconCache.emplace(
                                list, scanDesktopIconItems(client.Get(), cache.Get(), list)).first;
                        }
                        RECT bestIcon{};
                        for (const RECT& icon : it->second) {
                            if (PtInRect(&icon, query.point) &&
                                (!rectValid(bestIcon) || rectArea(icon) < rectArea(bestIcon)))
                                bestIcon = icon;
                        }
                        if (rectSelectable(bestIcon)) resultPath.push_back(bestIcon);
                    }
                    resultPath = clipAndDedupePath(resultPath, monitorClip, query.point);
                } else {
                    const RECT topBounds = intersectRect(query.bounds, self->desktop);
                    std::vector<RECT> drilled;
                    RECT drilledBase = topBounds;
                    bool drilledFiner = false;

                    if (DrillTree* topTree = getTree(query.hwnd, topBounds)) {
                        const bool ok = walkTree(
                            *topTree, query.point, cache.Get(), self->sequence, query.sequence, drilled);
                        drilledFiner = ok && drilled.size() >= 2;
                    }

                    const HWND anchor = anchorChildAt(query.hwnd, query.point);
                    const bool topCoarse = !drilledFiner || drilled.empty() ||
                        isPageLevelRect(drilled.back(), drilledBase);
                    if (self->sequence == query.sequence && topCoarse && anchor != query.hwnd) {
                        RECT anchorFrame{};
                        if (windowBounds(anchor, anchorFrame)) {
                            const RECT anchorBounds = intersectRect(anchorFrame, self->desktop);
                            if (DrillTree* anchorTree = getTree(anchor, anchorBounds)) {
                                std::vector<RECT> anchorPath;
                                const bool ok = walkTree(
                                    *anchorTree, query.point, cache.Get(), self->sequence, query.sequence, anchorPath);
                                const bool anchorFiner = ok && anchorPath.size() >= 2;
                                if (anchorFiner &&
                                    (!drilledFiner || rectArea(anchorPath.back()) < rectArea(drilled.back()))) {
                                    drilled = std::move(anchorPath);
                                    drilledFiner = true;
                                    drilledBase = anchorBounds;
                                }
                            }
                        }
                    }

                    // MSAA fallback when UIA stops at a full-page box or yields no child control.
                    const bool needMsaa = !drilledFiner || drilled.empty() ||
                        isPageLevelRect(drilled.back(), drilledBase);
                    RECT msaaLeaf{};
                    if (self->sequence == query.sequence && needMsaa) {
                        msaaLeaf = msaaHitAt(anchor, query.point);
                        if (!rectSelectable(msaaLeaf) && anchor != query.hwnd)
                            msaaLeaf = msaaHitAt(query.hwnd, query.point);
                        msaaLeaf = intersectRect(msaaLeaf, drilledBase);
                    }

                    resultPath.push_back(topBounds);
                    if (rectSelectable(msaaLeaf) &&
                        (!drilledFiner || drilled.empty() || rectArea(msaaLeaf) < rectArea(drilled.back()))) {
                        for (const RECT& r : drilled) {
                            if (rectContainsRect(r, msaaLeaf)) resultPath.push_back(r);
                        }
                        resultPath.push_back(msaaLeaf);
                    } else {
                        for (const RECT& r : drilled) resultPath.push_back(r);
                    }
                    resultPath = clipAndDedupePath(resultPath, monitorClip, query.point);
                }

                if (self->sequence != query.sequence) continue;
                self->dispatcher.TryEnqueue([self, sequence = query.sequence, from = query.descendFrom, path = std::move(resultPath)]() mutable {
                    if (self->sequence != sequence || path.empty()) return;
                    auto selection = path.size() - 1;
                    if (from) {
                        const auto parent = std::find_if(path.begin(), path.end(), [&](const RECT& bounds) {
                            return EqualRect(&bounds, &*from);
                        });
                        if (parent == path.end()) return;
                        selection = std::min(selection, static_cast<size_t>(parent - path.begin()) + 1);
                    }
                    self->path = std::move(path);
                    self->level = selection;
                    self->show(self->path[selection]);
                });
            }
        }
    }
    CoUninitialize();
}

HoverSelection::HoverSelection(RECT desktop, std::function<void(RECT)> show)
    : state(std::make_shared<State>(desktop, std::move(show)))
{
    // A provider may still be answering when the user closes the overlay. The worker owns its state until it returns.
    std::thread(State::run, state).detach();
}

HoverSelection::~HoverSelection()
{
    {
        std::scoped_lock lock(state->gate);
        state->stopping = true;
        ++state->sequence;
    }
    state->wake.notify_one();
}

void HoverSelection::move(POINT screen)
{
    auto& s = *state;
    if (s.locked && !s.path.empty() && PtInRect(&s.path[s.level], screen)) return;
    if (!s.locked && s.hasHover && s.point.x == screen.x && s.point.y == screen.y) return;
    s.locked = false;
    s.point = screen;

    const auto hit = std::find_if(s.windows.begin(), s.windows.end(), [screen](const auto& window) {
        return PtInRect(&window.bounds, screen);
    });
    const HWND targetHwnd = hit != s.windows.end() ? hit->hwnd : nullptr;
    const RECT monitorClip = monitorRectAt(screen, s.desktop);
    const RECT queryBounds = hit != s.windows.end() ? hit->bounds : monitorClip;
    const RECT displayBounds = hit != s.windows.end()
        ? intersectRect(hit->bounds, monitorClip)
        : monitorClip;

    const bool targetChanged = !s.hasHover || s.hoveredHwnd != targetHwnd ||
        !EqualRect(&s.hoveredBounds, &queryBounds);
    if (targetChanged || s.path.empty() || !PtInRect(&s.path[s.level], screen)) {
        s.path = {displayBounds};
        s.level = 0;
        s.show(displayBounds);
    }
    s.hasHover = true;
    s.hoveredHwnd = targetHwnd;
    s.hoveredBounds = queryBounds;
    s.request(targetHwnd, queryBounds, screen);
}

void HoverSelection::wheel(POINT screen, float direction)
{
    auto& s = *state;
    if (!s.hasHover || direction == 0 || s.path.empty() || !PtInRect(&s.path[s.level], screen)) return;
    s.locked = true;
    if (direction > 0) {
        if (s.level > 0) --s.level;
    } else if (s.level + 1 < s.path.size() && PtInRect(&s.path[s.level + 1], screen)) {
        ++s.level;
    } else {
        s.request(s.hoveredHwnd, s.hoveredBounds, screen, s.path[s.level]);
        return;
    }
    s.cancel();
    s.show(s.path[s.level]);
}

void HoverSelection::freeze()
{
    state->cancel();
    state->hasHover = false;
    state->hoveredHwnd = nullptr;
    state->hoveredBounds = {};
    state->locked = false;
}
