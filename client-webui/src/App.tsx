import { useState, useEffect, useCallback } from 'react';
import type { ClientNode, NodeId, SortOrder } from './types';
import { api } from './api';
import { FolderGrid } from './components/FolderGrid';
import { ImageViewer } from './components/ImageViewer';
import { MetadataPanel } from './components/MetadataPanel';
import { Toolbar } from './components/Toolbar';

export default function App() {
    const [nodes, setNodes] = useState<ClientNode[]>([]);
    const [path, setPath] = useState<{ id: NodeId | null; name: string }[]>([
        { id: null, name: '根目录' },
    ]);
    const [selected, setSelected] = useState<ClientNode | null>(null);
    const [viewerIndex, setViewerIndex] = useState<number | null>(null);
    const [loading, setLoading] = useState(false);
    const [searchMode, setSearchMode] = useState(false);
    // 当前文件夹的排序方式，进入文件夹时从节点的 sort_order 初始化
    const [sortOrder, setSortOrder] = useState<SortOrder>('NameAsc');
    const [statusTick, setStatusTick] = useState(0);
    const [toast, setToast] = useState<string | null>(null);

    const currentFolderId = path[path.length - 1].id;

    const showToast = (msg: string) => {
        setToast(msg);
        setTimeout(() => setToast(null), 3000);
    };

    const loadNodes = useCallback(async () => {
        setLoading(true);
        try {
            const data = currentFolderId
                ? await api.listChildren(currentFolderId)
                : await api.listRoots();
            setNodes(data);
        } catch (e) {
            console.error('加载失败', e);
        } finally {
            setLoading(false);
        }
    }, [currentFolderId]);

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
        // 如果更新的是当前文件夹的排序方式，同步更新排序状态
        if (updated.id === currentFolderId && updated.sort_order !== sortOrder) {
            setSortOrder(updated.sort_order);
        }
        setStatusTick((t) => t + 1);
    };

    // 切换排序时保存到当前文件夹
    const handleSortChange = async (sort: SortOrder) => {
        setSortOrder(sort);
        if (currentFolderId) {
            try {
                await api.updateNode(currentFolderId, { sort_order: sort });
                setStatusTick((t) => t + 1);
            } catch (e) {
                console.error('保存排序失败', e);
            }
        }
    };

    const handleSyncDone = (msg: string) => {
        showToast(msg);
        loadNodes();
        setStatusTick((t) => t + 1);
    };

    const handleDelete = async (id: NodeId) => {
        await api.deleteNode(id);
        setStatusTick((t) => t + 1);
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
                onRefresh={loadNodes}
                sortOrder={sortOrder}
                onSortChange={handleSortChange}
                statusTick={statusTick}
                onSyncDone={handleSyncDone}
            />

            <div className="flex flex-1 overflow-hidden">
                <main className="flex-1 overflow-y-auto p-4">
                    {loading ? (
                        <div className="flex items-center justify-center h-full text-gray-500">
                            加载中...
                        </div>
                    ) : nodes.length === 0 ? (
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

            {/* Toast 通知 */}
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

