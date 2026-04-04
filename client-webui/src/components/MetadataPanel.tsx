import { useState, useEffect } from 'react';
import type { CacheTier, ClientNode, NodeId, SortOrder } from '../types';
import { api } from '../api';
import { MoveNodeSection } from './MoveNodeSection';

interface MetadataPanelProps {
    node: ClientNode;
    onUpdated: (node: ClientNode) => void;
    onStructureChanged: () => void;
    onDelete: (id: NodeId) => Promise<void>;
    onClose: () => void;
}

export function MetadataPanel({
    node,
    onUpdated,
    onStructureChanged,
    onDelete,
    onClose,
}: MetadataPanelProps) {
    const [name, setName] = useState(node.name);
    const [remark, setRemark] = useState(node.remark ?? '');
    const [tagInput, setTagInput] = useState('');
    const [saving, setSaving] = useState(false);

    useEffect(() => {
        setName(node.name);
        setRemark(node.remark ?? '');
        setTagInput('');
    }, [node.id]);

    const isFolder = node.node_type === 'Folder';

    const saveName = async () => {
        if (name === node.name || !name.trim()) return;
        setSaving(true);
        try {
            const updated = await api.updateNode(node.id, { name: name.trim() });
            onUpdated(updated);
        } finally {
            setSaving(false);
        }
    };

    const saveRemark = async () => {
        if (remark === (node.remark ?? '')) return;
        setSaving(true);
        try {
            const updated = await api.updateNode(node.id, {
                remark: remark.trim() || null,
            });
            onUpdated(updated);
        } finally {
            setSaving(false);
        }
    };

    const setRating = async (rating: number | null) => {
        const updated = await api.updateNode(node.id, { rating });
        onUpdated(updated);
    };

    const addTag = async () => {
        const tag = tagInput.trim();
        if (!tag || node.tags.includes(tag)) return;
        const updated = await api.updateNode(node.id, { tags: [...node.tags, tag] });
        onUpdated(updated);
        setTagInput('');
    };

    const removeTag = async (tag: string) => {
        const updated = await api.updateNode(node.id, {
            tags: node.tags.filter((t) => t !== tag),
        });
        onUpdated(updated);
    };

    const setSortOrder = async (sort: SortOrder) => {
        const updated = await api.updateNode(node.id, { sort_order: sort });
        onUpdated(updated);
    };

    const setPinLevel = async (level: CacheTier) => {
        await api.setPinLevel(node.id, level);
        onUpdated({ ...node, pin_level: level });
    };

    const sortOptions: { value: SortOrder; label: string }[] = [
        { value: 'NameAsc', label: '名称 ↑' },
        { value: 'NameDesc', label: '名称 ↓' },
        { value: 'CreatedAtAsc', label: '创建时间 ↑' },
        { value: 'CreatedAtDesc', label: '创建时间 ↓' },
        { value: 'RatingDesc', label: '评分 ↓' },
    ];

    const pinLevels: { value: CacheTier; label: string }[] = [
        { value: 'None', label: '继承上级' },
        { value: 'Resampled', label: '重采样' },
        { value: 'Full', label: '原始文件' },
    ];

    return (
        <aside className="w-72 bg-gray-900 border-l border-gray-800 overflow-y-auto p-4 flex flex-col gap-4">
            <div className="flex items-center justify-between">
                <h3 className="text-sm font-semibold text-gray-300">属性</h3>
                <button onClick={onClose} className="text-gray-500 hover:text-gray-300 text-sm">
                    ✕
                </button>
            </div>

            {/* 名称 */}
            <div>
                <label className="text-xs text-gray-500 block mb-1">名称</label>
                <input
                    value={name}
                    onChange={(e) => setName(e.target.value)}
                    onBlur={saveName}
                    onKeyDown={(e) => e.key === 'Enter' && saveName()}
                    className="w-full bg-gray-800 text-gray-100 rounded px-2 py-1 text-sm
                     border border-gray-700 focus:border-blue-500 focus:outline-none"
                />
            </div>

            {/* 备注 */}
            <div>
                <label className="text-xs text-gray-500 block mb-1">备注</label>
                <textarea
                    value={remark}
                    onChange={(e) => setRemark(e.target.value)}
                    onBlur={saveRemark}
                    rows={3}
                    className="w-full bg-gray-800 text-gray-100 rounded px-2 py-1 text-sm
                     border border-gray-700 focus:border-blue-500 focus:outline-none resize-none"
                />
            </div>

            {/* 评分 */}
            <div>
                <label className="text-xs text-gray-500 block mb-1">评分</label>
                <div className="flex gap-1 items-center">
                    {[1, 2, 3, 4, 5].map((star) => (
                        <button
                            key={star}
                            onClick={() => setRating(node.rating === star ? null : star)}
                            className={`text-xl ${node.rating != null && star <= node.rating
                                ? 'text-yellow-400'
                                : 'text-gray-600 hover:text-yellow-300'
                                }`}
                        >
                            ★
                        </button>
                    ))}
                    {node.rating != null && (
                        <button
                            onClick={() => setRating(null)}
                            className="text-gray-500 hover:text-gray-300 text-sm ml-1"
                            title="清除评分"
                        >
                            ✕
                        </button>
                    )}
                </div>
            </div>

            {/* 标签 */}
            <div>
                <label className="text-xs text-gray-500 block mb-1">标签</label>
                <div className="flex flex-wrap gap-1 mb-2">
                    {node.tags.map((tag) => (
                        <span
                            key={tag}
                            className="inline-flex items-center gap-1 bg-gray-700 text-gray-200 rounded px-2 py-0.5 text-xs"
                        >
                            {tag}
                            <button
                                onClick={() => removeTag(tag)}
                                className="text-gray-400 hover:text-red-400"
                            >
                                ×
                            </button>
                        </span>
                    ))}
                </div>
                <div className="flex gap-1">
                    <input
                        value={tagInput}
                        onChange={(e) => setTagInput(e.target.value)}
                        onKeyDown={(e) => e.key === 'Enter' && addTag()}
                        placeholder="添加标签"
                        className="flex-1 bg-gray-800 text-gray-100 rounded px-2 py-1 text-xs
                       border border-gray-700 focus:border-blue-500 focus:outline-none"
                    />
                    <button
                        onClick={addTag}
                        className="px-2 py-1 bg-gray-700 text-gray-300 rounded text-xs hover:bg-gray-600"
                    >
                        +
                    </button>
                </div>
            </div>

            {/* 文件夹排序方式 */}
            {isFolder && (
                <div>
                    <label className="text-xs text-gray-500 block mb-1">排序方式</label>
                    <select
                        value={node.sort_order}
                        onChange={(e) => setSortOrder(e.target.value as SortOrder)}
                        className="w-full bg-gray-800 text-gray-100 rounded px-2 py-1 text-sm
                       border border-gray-700 focus:border-blue-500 focus:outline-none"
                    >
                        {sortOptions.map((opt) => (
                            <option key={opt.value} value={opt.value}>
                                {opt.label}
                            </option>
                        ))}
                    </select>
                </div>
            )}

            {/* 缓存级别（文件夹和文件均可设置，文件夹作为子节点默认值） */}
            <div>
                <label className="text-xs text-gray-500 block mb-1">缓存要求</label>
                <select
                    value={node.pin_level}
                    onChange={(e) => setPinLevel(e.target.value as CacheTier)}
                    className="w-full bg-gray-800 text-gray-100 rounded px-2 py-1 text-sm
                   border border-gray-700 focus:border-blue-500 focus:outline-none"
                >
                    {pinLevels.map((opt) => (
                        <option key={opt.value} value={opt.value}>
                            {opt.label}
                        </option>
                    ))}
                </select>
            </div>

            <MoveNodeSection
                node={node}
                onUpdated={onUpdated}
                onStructureChanged={onStructureChanged}
            />

            {/* 信息 */}
            <div className="text-xs text-gray-600 space-y-1">
                <p>类型：{isFolder ? '文件夹' : '文件'}</p>
                <p>状态：{syncStatusLabel(node.sync_status, node.content_tier)}</p>
                {!isFolder && <p>本地缓存：{cacheTierLabel(node.content_tier)}</p>}
                <p>实际缓存底线：{effectivePinLabel(node.effective_pin)}</p>
                <p>版本：{node.version}</p>
                <p>创建：{new Date(node.created_at).toLocaleString()}</p>
            </div>

            {/* 删除 */}
            <button
                onClick={() => {
                    if (confirm(`确定删除 "${node.name}"？`)) onDelete(node.id);
                }}
                disabled={saving}
                className="mt-auto px-3 py-2 bg-red-900 text-red-200 rounded text-sm hover:bg-red-800"
            >
                删除
            </button>
        </aside>
    );
}

function syncStatusLabel(s: string, contentTier: string): string {
    switch (s) {
        case 'Synced':
            if (contentTier === 'None') return '已入库（仅远端）';
            if (contentTier === 'Resampled') return '已入库（重采样）';
            return '已入库';
        case 'LocalOnly': return '本地未提交';
        case 'Modified': return '有修改';
        case 'PendingDelete': return '待删除';
        default: return s;
    }
}

function cacheTierLabel(s: string): string {
    switch (s) {
        case 'None': return '无本地内容';
        case 'Resampled': return '重采样';
        case 'Full': return '完整';
        default: return s;
    }
}

function effectivePinLabel(s: string): string {
    switch (s) {
        case 'None': return '仅缩略图';
        case 'Resampled': return '重采样';
        case 'Full': return '原始文件';
        default: return s;
    }
}
