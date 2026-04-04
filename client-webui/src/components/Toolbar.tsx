import { useState } from 'react';
import type { NodeId, SortOrder, SyncSummary } from '../types';
import { api } from '../api';
import { CreateFolderDialog } from './CreateFolderDialog';

interface ToolbarProps {
    path: { id: NodeId | null; name: string }[];
    onNavigateBack: (index: number) => void;
    onSearch: (params: {
        q?: string;
        min_rating?: number;
        has_rating?: boolean;
        tags?: string;
    }) => void;
    searchMode: boolean;
    onExitSearch: () => void;
    folderId: NodeId | null;
    onRefresh?: () => void;
    onImportDone: (msg: string) => void;
    onCreateFolder: (name: string) => Promise<void>;
    sortOrder: SortOrder;
    onSortChange: (sort: SortOrder) => void;
    // 由 App.tsx 管理，WS 驱动实时更新
    syncStatus: SyncSummary | null;
    wsConnected: boolean;
    onSyncDone: (msg: string, status?: SyncSummary) => void;
}

export function Toolbar({
    path,
    onNavigateBack,
    onSearch,
    searchMode,
    onExitSearch,
    folderId,
    onRefresh,
    onImportDone,
    onCreateFolder,
    sortOrder,
    onSortChange,
    syncStatus,
    wsConnected,
    onSyncDone,
}: ToolbarProps) {
    const [query, setQuery] = useState('');
    const [minRating, setMinRating] = useState<number | null>(null);
    const [showImport, setShowImport] = useState(false);
    const [showCreateFolder, setShowCreateFolder] = useState(false);
    const [importPath, setImportPath] = useState('');
    const [showTags, setShowTags] = useState(false);
    const [allTags, setAllTags] = useState<string[]>([]);

    const handleSearch = () => {
        if (query.trim() || minRating !== null) {
            onSearch({ q: query.trim() || undefined, min_rating: minRating ?? undefined });
        }
    };

    // 点击星级筛选：同一颗星再次点击则取消筛选
    const handleStarFilter = (star: number) => {
        if (minRating === star) {
            setMinRating(null);
            if (query.trim()) {
                onSearch({ q: query.trim() });
            } else {
                onExitSearch();
            }
        } else {
            setMinRating(star);
            onSearch({ q: query.trim() || undefined, min_rating: star });
        }
    };

    const handleExitSearch = () => {
        setMinRating(null);
        onExitSearch();
    };

    const handleTagClick = (tag: string) => {
        onSearch({ tags: tag });
        setShowTags(false);
    };

    const handleImport = async () => {
        if (!importPath.trim()) return;
        try {
            const result = await api.importDir(importPath.trim(), folderId ?? undefined);
            setShowImport(false);
            setImportPath('');
            onImportDone(`导入成功：${result.imported} 个文件`);
        } catch (e: unknown) {
            const msg = e instanceof Error ? e.message : String(e);
            alert(`导入失败：${msg}`);
        }
    };

    const handleSync = async () => {
        try {
            const result = await api.triggerSync();
            const parts: string[] = [];
            if (result.synced_nodes > 0) parts.push(`同步 ${result.synced_nodes} 个节点`);
            if (result.synced_blobs > 0) parts.push(`${result.synced_blobs} 个 blob`);
            if (result.pending_ops > 0) parts.push(`${result.pending_ops} 个待推送`);
            onSyncDone(
                parts.length > 0 ? `同步完成：${parts.join('，')}` : '同步完成，无新变更',
                result,
            );
        } catch (e: unknown) {
            const msg = e instanceof Error ? e.message : String(e);
            onSyncDone(`同步失败：${msg}`);
        }
    };

    const loadTags = async () => {
        try {
            const tags = await api.listTags();
            setAllTags(tags);
            setShowTags(true);
        } catch (e) {
            console.error(e);
        }
    };

    return (
        <header className="bg-gray-900 border-b border-gray-800 px-4 py-2">
            <div className="flex items-center gap-3">
                {/* 面包屑 */}
                <nav className="flex items-center gap-1 text-sm min-w-0 flex-shrink">
                    {searchMode ? (
                        <button
                            onClick={handleExitSearch}
                            className="text-blue-400 hover:text-blue-300"
                        >
                            ← 返回
                        </button>
                    ) : (
                        path.map((item, i) => (
                            <span key={i} className="flex items-center">
                                {i > 0 && <span className="text-gray-600 mx-1">/</span>}
                                <button
                                    onClick={() => onNavigateBack(i)}
                                    className={`hover:text-blue-400 truncate max-w-32 ${i === path.length - 1 ? 'text-white' : 'text-gray-400'
                                        }`}
                                >
                                    {item.name}
                                </button>
                            </span>
                        ))
                    )}
                </nav>

                {/* 搜索栏 */}
                <div className="flex items-center gap-2 flex-1 max-w-2xl">
                    <input
                        type="text"
                        value={query}
                        onChange={(e) => setQuery(e.target.value)}
                        onKeyDown={(e) => e.key === 'Enter' && handleSearch()}
                        placeholder="搜索名称或备注…"
                        className="flex-1 bg-gray-800 text-gray-100 rounded px-3 py-1.5 text-sm
                       border border-gray-700 focus:border-blue-500 focus:outline-none"
                    />
                    <button
                        onClick={handleSearch}
                        className="px-3 py-1.5 bg-blue-600 text-white rounded text-sm hover:bg-blue-500"
                    >
                        搜索
                    </button>
                    {/* 星级筛选：点击指定星数筛选，再次点击取消 */}
                    <div className="flex gap-0.5 items-center">
                        {[1, 2, 3, 4, 5].map((star) => (
                            <button
                                key={star}
                                onClick={() => handleStarFilter(star)}
                                title={`${star}星及以上`}
                                className={`text-base leading-none ${minRating !== null && star <= minRating
                                    ? 'text-yellow-400'
                                    : 'text-gray-600 hover:text-yellow-300'
                                    }`}
                            >
                                ★
                            </button>
                        ))}
                    </div>
                    <button
                        onClick={loadTags}
                        className="px-2 py-1.5 text-gray-400 hover:text-gray-200 text-sm"
                        title="按标签搜索"
                    >
                        标签
                    </button>
                </div>

                {/* 排序 */}
                <select
                    value={sortOrder}
                    onChange={(e) => onSortChange(e.target.value as SortOrder)}
                    className="bg-gray-800 text-gray-300 rounded px-2 py-1.5 text-sm border border-gray-700"
                    title="显示排序"
                >
                    <option value="NameAsc">名称 ↑</option>
                    <option value="NameDesc">名称 ↓</option>
                    <option value="CreatedAtAsc">时间 ↑</option>
                    <option value="CreatedAtDesc">时间 ↓</option>
                    <option value="RatingDesc">评分 ↓</option>
                </select>

                {/* 操作按钮 + 状态 */}
                <div className="flex items-center gap-2">
                    <button
                        onClick={() => setShowCreateFolder(true)}
                        disabled={searchMode}
                        className="px-3 py-1.5 bg-gray-700 text-gray-200 rounded text-sm hover:bg-gray-600 disabled:cursor-not-allowed disabled:opacity-40"
                        title={searchMode ? '请先退出搜索再创建文件夹' : '新建文件夹'}
                    >
                        新建文件夹
                    </button>
                    <button
                        onClick={() => setShowImport(!showImport)}
                        className="px-3 py-1.5 bg-gray-700 text-gray-200 rounded text-sm hover:bg-gray-600"
                    >
                        导入
                    </button>
                    <button
                        onClick={handleSync}
                        className="px-3 py-1.5 bg-gray-700 text-gray-200 rounded text-sm hover:bg-gray-600"
                    >
                        同步
                    </button>

                    {/* 连接状态 + 同步摘要 */}
                    <span className="flex items-center gap-1.5 text-xs">
                        {/* WS 连接状态 */}
                        <span
                            className={wsConnected ? 'text-green-400' : 'text-red-400'}
                            title={wsConnected ? '实时连接正常' : 'WebSocket 断开'}
                        >
                            ●
                        </span>
                        {/* 服务端连接（来自 syncStatus）*/}
                        {syncStatus && !syncStatus.server_connected && (
                            <span className="text-red-400" title="服务端离线">
                                服务端离线
                            </span>
                        )}
                        {syncStatus && syncStatus.pending_ops > 0 && (
                            <span className="text-amber-400" title="待同步的本地修改数">
                                {syncStatus.pending_ops} 待推送
                            </span>
                        )}
                        {syncStatus && syncStatus.remote_pending !== 0 && (
                            <span className="text-blue-400" title="服务端有未拉取的变更">
                                {syncStatus.remote_pending === -1
                                    ? '需初始同步'
                                    : `${syncStatus.remote_pending} 待拉取`}
                            </span>
                        )}
                        {syncStatus && syncStatus.pin_downloads_pending > 0 && (
                            <span className="text-purple-400" title="Pin 下载进度">
                                {syncStatus.pin_downloading ? '⟳ ' : ''}
                                {syncStatus.pin_downloads_pending} 待下载
                            </span>
                        )}
                    </span>
                </div>
            </div>

            {/* 导入弹出 */}
            {showImport && (
                <div className="mt-2 flex items-center gap-2">
                    <input
                        type="text"
                        value={importPath}
                        onChange={(e) => setImportPath(e.target.value)}
                        placeholder="本地目录路径，例如 /home/user/photos"
                        className="flex-1 bg-gray-800 text-gray-100 rounded px-3 py-1.5 text-sm
                       border border-gray-700 focus:border-blue-500 focus:outline-none"
                    />
                    <button
                        onClick={handleImport}
                        className="px-3 py-1.5 bg-green-600 text-white rounded text-sm hover:bg-green-500"
                    >
                        开始导入
                    </button>
                </div>
            )}

            {/* 标签列表弹出 */}
            {showTags && (
                <div className="mt-2 flex flex-wrap gap-2">
                    {allTags.length === 0 ? (
                        <span className="text-gray-500 text-sm">暂无标签</span>
                    ) : (
                        allTags.map((tag) => (
                            <button
                                key={tag}
                                onClick={() => handleTagClick(tag)}
                                className="px-2 py-1 bg-gray-700 text-gray-200 rounded text-xs hover:bg-gray-600"
                            >
                                {tag}
                            </button>
                        ))
                    )}
                    <button
                        onClick={() => setShowTags(false)}
                        className="px-2 py-1 text-gray-500 text-xs hover:text-gray-300"
                    >
                        关闭
                    </button>
                </div>
            )}

            <CreateFolderDialog
                open={showCreateFolder}
                parentName={path[path.length - 1]?.name ?? '根目录'}
                onClose={() => setShowCreateFolder(false)}
                onCreate={onCreateFolder}
            />
        </header>
    );
}
