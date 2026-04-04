import { useState, useEffect, useCallback, useRef } from 'react';
import type { ClientNode, NodeId, SortOrder, SyncSummary } from './types';
import { api } from './api';
import { useWebSocket, buildWsUrl } from './hooks/useWebSocket';
import type { WsEvent } from './hooks/useWebSocket';
import { FolderGrid } from './components/FolderGrid';
import { ImageViewer } from './components/ImageViewer';
import { MetadataPanel } from './components/MetadataPanel';
import { Toolbar } from './components/Toolbar';

// WS URL 在模块级建立，避免每次渲染重新计算
const WS_URL = buildWsUrl('/api/ws');

export default function App() {
    const [nodes, setNodes] = useState<ClientNode[]>([]);
    const [path, setPath] = useState<{ id: NodeId | null; name: string }[]>([
        { id: null, name: '根目录' },
    ]);
    const [selected, setSelected] = useState<ClientNode | null>(null);
    const [viewerIndex, setViewerIndex] = useState<number | null>(null);
    const [loading, setLoading] = useState(false);
    const [searchMode, setSearchMode] = useState(false);
    const [sortOrder, setSortOrder] = useState<SortOrder>('NameAsc');
    const [toast, setToast] = useState<string | null>(null);
    const [syncStatus, setSyncStatus] = useState<SyncSummary | null>(null);
    const [wsConnected, setWsConnected] = useState(false);

    const currentFolderId = path[path.length - 1].id;

    // 用 ref 让 WS 事件处理器始终访问最新的 loadNodes / searchMode，避免 stale closure
    const loadNodesRef = useRef<() => Promise<void>>(() => Promise.resolve());
    const searchModeRef = useRef(searchMode);
    useEffect(() => { searchModeRef.current = searchMode; }, [searchMode]);

    const showToast = (msg: string) => {
        setToast(msg);
        setTimeout(() => setToast(null), 3000);
    };

    const refreshSyncStatus = useCallback(() => {
        api.syncStatus().then(setSyncStatus).catch(() => { });
    }, []);

    // 初始拉取同步状态
    useEffect(() => { refreshSyncStatus(); }, [refreshSyncStatus]);

    // WebSocket：接收服务端推送事件，驱动视图更新
    useWebSocket(WS_URL, {
        onConnect: () => setWsConnected(true),
        onDisconnect: () => setWsConnected(false),
        onEvent: useCallback((event: WsEvent) => {
            switch (event.type) {
                case 'NodesChanged':
                case 'SyncCompleted':
                    // 非搜索模式下刷新当前列表
                    if (!searchModeRef.current) {
                        loadNodesRef.current();
                    }
                    // 节点变更（含 pin 级别）可能影响同步状态，统一刷新
                    refreshSyncStatus();
                    break;
                case 'BlobCached': {
                    const { blob_id, tier } = event.data;
                    // 'thumbnail' 事件只表示缩略图已缓存，不影响 content_tier
                    // 'full'/'resampled' 才更新内容级别
                    const updateContentTier = tier !== 'thumbnail';
                    const newTier =
                        tier === 'full' ? 'Full' :
                            tier === 'resampled' ? 'Resampled' : undefined;
                    const patch = {
                        has_thumbnail: true,
                        ...(updateContentTier && newTier ? { content_tier: newTier as ClientNode['content_tier'] } : {}),
                    };
                    setNodes(prev => prev.map(n =>
                        n.blob_id === blob_id ? { ...n, ...patch } : n
                    ));
                    // 同步更新 selected，防止面板显示过时状态
                    setSelected(prev =>
                        prev?.blob_id === blob_id ? { ...prev, ...patch } : prev
                    );
                    break;
                }
                case 'PinProgress': {
                    const { pending, active } = event.data;
                    setSyncStatus(prev => prev
                        ? { ...prev, pin_downloads_pending: pending, pin_downloading: active }
                        : prev
                    );
                    break;
                }
            }
        }, [refreshSyncStatus]),
    });

    const loadNodes = useCallback(async () => {
        setLoading(true);
        try {
            const data = currentFolderId
                ? await api.listChildren(currentFolderId)
                : await api.listRoots();
            setNodes(data);
            // 同步 selected，防止 MetadataPanel 显示过时的 content_tier / has_thumbnail
            setSelected(prev => prev ? (data.find(n => n.id === prev.id) ?? prev) : null);
        } catch (e) {
            console.error('加载失败', e);
        } finally {
            setLoading(false);
        }
    }, [currentFolderId]);

    // 同步 ref，让 WS handler 始终能调用最新版本的 loadNodes
    useEffect(() => { loadNodesRef.current = loadNodes; }, [loadNodes]);

    // 进入文件夹时，读取该文件夹的 sort_order 作为排序方式
    useEffect(() => {
        if (currentFolderId) {
            api.getNode(currentFolderId).then((node) => {
                setSortOrder(node.sort_order);
            }).catch(() => { });
        } else {
            setSortOrder('NameAsc');
        }
    }, [currentFolderId]);

    useEffect(() => {
        if (!searchMode) loadNodes();
    }, [loadNodes, searchMode]);

    const navigateTo = (id: NodeId, name: string) => {
        setPath((p) => [...p, { id, name }]);
        setSelected(null);
        setViewerIndex(null);
    };

    const navigateBack = (index: number) => {
        setPath((p) => p.slice(0, index + 1));
        setSelected(null);
        setViewerIndex(null);
    };

    const handleSearch = async (params: {
        q?: string;
        min_rating?: number;
        has_rating?: boolean;
        tags?: string;
    }) => {
        setLoading(true);
        setSearchMode(true);
        try {
            const data = await api.search(params);
            setNodes(data);
        } catch (e) {
            console.error('搜索失败', e);
        } finally {
            setLoading(false);
        }
    };

    const exitSearch = () => {
        setSearchMode(false);
        setSelected(null);
    };

    const handleNodeClick = (node: ClientNode, index: number) => {
        if (node.node_type === 'Folder') {
            navigateTo(node.id, node.name);
        } else {
            setSelected(node);
            setViewerIndex(index);
        }
    };

    const handleNodeUpdated = (updated: ClientNode) => {
        setNodes((prev) =>
            prev.map((n) => (n.id === updated.id ? updated : n))
        );
        setSelected(updated);
        if (updated.id === currentFolderId && updated.sort_order !== sortOrder) {
            setSortOrder(updated.sort_order);
        }
    };

    const handleSortChange = async (sort: SortOrder) => {
        setSortOrder(sort);
        if (currentFolderId) {
            try {
                await api.updateNode(currentFolderId, { sort_order: sort });
            } catch (e) {
                console.error('保存排序失败', e);
            }
        }
    };

    const handleImportDone = useCallback((msg: string) => {
        showToast(msg);
        // 导入后 pending_ops 增加，需要刷新同步状态
        refreshSyncStatus();
        loadNodes();
    }, [refreshSyncStatus, loadNodes]);

    const handleSyncDone = (msg: string, status?: SyncSummary) => {
        showToast(msg);
        if (status) setSyncStatus(status);
        else refreshSyncStatus();
        loadNodes();
    };

    const handleDelete = async (id: NodeId) => {
        await api.deleteNode(id);
        setNodes((prev) => {
            const newNodes = prev.filter((n) => n.id !== id);
            if (viewerIndex !== null) {
                const deletedNode = prev[viewerIndex];
                if (deletedNode?.id === id) {
                    const newMediaNodes = newNodes.filter(isMedia);
                    const oldMediaIndex = prev.filter(isMedia).findIndex(n => n.id === id);
                    if (newMediaNodes.length === 0) {
                        setViewerIndex(null);
                        setSelected(null);
                    } else {
                        const nextMediaNode = newMediaNodes[Math.min(oldMediaIndex, newMediaNodes.length - 1)];
                        const nextIndex = newNodes.findIndex(n => n.id === nextMediaNode.id);
                        setViewerIndex(nextIndex);
                        setSelected(nextMediaNode);
                    }
                }
            }
            if (selected?.id === id && viewerIndex === null) {
                setSelected(null);
            }
            return newNodes;
        });
    };

    const mediaNodes = nodes.filter(
        (n) => n.node_type === 'File' && n.blob_id && isMedia(n)
    );

    const mediaViewerIdx =
        viewerIndex !== null
            ? mediaNodes.findIndex((n) => n.id === nodes[viewerIndex]?.id)
            : null;

    return (
        <div className="flex flex-col h-screen">
            <Toolbar
                path={path}
                onNavigateBack={navigateBack}
                onSearch={handleSearch}
                searchMode={searchMode}
                onExitSearch={exitSearch}
                folderId={currentFolderId}
                onImportDone={handleImportDone}
                sortOrder={sortOrder}
                onSortChange={handleSortChange}
                syncStatus={syncStatus}
                wsConnected={wsConnected}
                onSyncDone={handleSyncDone}
            />

            <div className="flex flex-1 overflow-hidden">
                <main className="flex-1 overflow-y-auto p-4">
                    {/* 首次加载（列表为空）才显示占位符，避免刷新时闪烁 */}
                    {loading && nodes.length === 0 ? (
                        <div className="flex items-center justify-center h-full text-gray-500">
                            加载中...
                        </div>
                    ) : !loading && nodes.length === 0 ? (
                        <div className="flex items-center justify-center h-full text-gray-500">
                            {searchMode ? '无搜索结果' : '空文件夹'}
                        </div>
                    ) : (
                        <FolderGrid
                            nodes={nodes}
                            onNodeClick={handleNodeClick}
                            onSelect={(n) => setSelected(n)}
                            selectedId={selected?.id ?? null}
                            sortOrder={sortOrder}
                        />
                    )}
                </main>

                {selected && (
                    <MetadataPanel
                        node={selected}
                        onUpdated={handleNodeUpdated}
                        onDelete={handleDelete}
                        onClose={() => setSelected(null)}
                    />
                )}
            </div>

            {mediaViewerIdx !== null && (
                <ImageViewer
                    images={mediaNodes}
                    startIndex={mediaViewerIdx}
                    onClose={() => setViewerIndex(null)}
                    onRate={async (id, rating) => {
                        const updated = await api.updateNode(id, { rating });
                        handleNodeUpdated(updated);
                    }}
                    onDelete={handleDelete}
                />
            )}

            {toast && (
                <div className="fixed bottom-4 left-1/2 -translate-x-1/2 bg-gray-800 text-gray-100 px-4 py-2 rounded-lg shadow-lg text-sm z-50 border border-gray-700">
                    {toast}
                </div>
            )}
        </div>
    );
}

function isMedia(node: ClientNode): boolean {
    return isImageName(node.name) || isVideoName(node.name);
}

function isImageName(name: string): boolean {
    return /\.(jpe?g|png|gif|webp|bmp|avif|svg)$/i.test(name);
}

function isVideoName(name: string): boolean {
    return /\.(mp4|webm|mkv|avi|mov|m4v)$/i.test(name);
}
