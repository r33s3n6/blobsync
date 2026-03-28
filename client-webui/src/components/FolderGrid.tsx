import type { ClientNode, NodeId, SortOrder } from '../types';
import { api } from '../api';

interface FolderGridProps {
    nodes: ClientNode[];
    onNodeClick: (node: ClientNode, index: number) => void;
    onSelect: (node: ClientNode) => void;
    selectedId: NodeId | null;
    sortOrder: SortOrder;
}

// 自然排序：将字符串中数字段作为数值比较，例如 1.jpg < 10.jpg < 10 (2).jpg < 11.jpg
function naturalCompare(a: string, b: string): number {
    const re = /(\d+)/;
    const ap = a.split(re);
    const bp = b.split(re);
    for (let i = 0; i < Math.max(ap.length, bp.length); i++) {
        const av = ap[i] ?? '';
        const bv = bp[i] ?? '';
        const an = parseInt(av, 10);
        const bn = parseInt(bv, 10);
        if (!isNaN(an) && !isNaN(bn)) {
            if (an !== bn) return an - bn;
        } else {
            const cmp = av.localeCompare(bv);
            if (cmp !== 0) return cmp;
        }
    }
    return ap.length - bp.length;
}

function sortNodes(nodes: ClientNode[], sort: SortOrder): ClientNode[] {
    return [...nodes].sort((a, b) => {
        // 文件夹始终在前
        const af = a.node_type === 'Folder' ? 0 : 1;
        const bf = b.node_type === 'Folder' ? 0 : 1;
        if (af !== bf) return af - bf;
        switch (sort) {
            case 'NameDesc':
                return naturalCompare(b.name, a.name);
            case 'CreatedAtAsc':
                return a.created_at.localeCompare(b.created_at);
            case 'CreatedAtDesc':
                return b.created_at.localeCompare(a.created_at);
            case 'RatingDesc': {
                const ar = a.rating ?? -1;
                const br = b.rating ?? -1;
                if (ar !== br) return br - ar;
                return naturalCompare(a.name, b.name);
            }
            case 'SizeAsc':
                if (a.name.length !== b.name.length) return a.name.length - b.name.length;
                return naturalCompare(a.name, b.name);
            case 'SizeDesc':
                if (a.name.length !== b.name.length) return b.name.length - a.name.length;
                return naturalCompare(a.name, b.name);
            case 'NameAsc':
            default:
                return naturalCompare(a.name, b.name);
        }
    });
}

export function FolderGrid({ nodes, onNodeClick, onSelect, selectedId, sortOrder }: FolderGridProps) {
    const sorted = sortNodes(nodes, sortOrder);
    return (
        <div className="grid gap-3" style={{
            gridTemplateColumns: 'repeat(auto-fill, minmax(200px, 1fr))',
        }}>
            {sorted.map((node) => (
                <Card
                    key={node.id}
                    node={node}
                    selected={node.id === selectedId}
                    onClick={() => onNodeClick(node, nodes.indexOf(node))}
                    onContextMenu={(e) => {
                        e.preventDefault();
                        onSelect(node);
                    }}
                />
            ))}
        </div>
    );
}

function Card({
    node,
    selected,
    onClick,
    onContextMenu,
}: {
    node: ClientNode;
    selected: boolean;
    onClick: () => void;
    onContextMenu: (e: React.MouseEvent) => void;
}) {
    const isFolder = node.node_type === 'Folder';
    const isImage = node.blob_id && isImageMime(node.name);
    const isVideo = node.blob_id && isVideoMime(node.name);

    // 文件夹用封面 blob_id，文件用自身 blob_id
    // 始终尝试请求缩略图，客户端会代理服务端按需生成
    const thumbId = isFolder ? node.cover_blob_id : node.blob_id;
    const imgUrl = thumbId ? api.thumbnailUrl(thumbId) : null;

    return (
        <div
            className={`group relative rounded-lg overflow-hidden cursor-pointer transition
        ${selected ? 'ring-2 ring-blue-500' : 'hover:ring-1 hover:ring-gray-600'}
        bg-gray-800`}
            onClick={onClick}
            onContextMenu={onContextMenu}
        >
            {/* 缩略图区域 */}
            <div className="aspect-square bg-gray-900 flex items-center justify-center overflow-hidden">
                {imgUrl ? (
                    <img
                        src={imgUrl}
                        alt={node.name}
                        className="w-full h-full object-cover"
                        loading="lazy"
                    />
                ) : isFolder ? (
                    <FolderIcon />
                ) : isVideo ? (
                    <VideoIcon />
                ) : (
                    <FileIcon />
                )}
            </div>

            {/* 底部信息 */}
            <div className="p-2">
                <p className="text-sm truncate">{node.name}</p>
                <div className="flex items-center gap-1 mt-0.5">
                    {node.rating && (
                        <span className="text-yellow-400 text-xs">
                            {'★'.repeat(node.rating)}
                        </span>
                    )}
                    {node.tags.length > 0 && (
                        <span className="text-gray-500 text-xs">
                            {node.tags.slice(0, 2).join(', ')}
                            {node.tags.length > 2 && '…'}
                        </span>
                    )}
                    <SyncBadge node={node} />
                </div>
            </div>
        </div>
    );
}

function SyncBadge({ node }: { node: ClientNode }) {
    const { sync_status, effective_pin, pin_satisfied } = node;

    if (sync_status === 'LocalOnly') {
        return (
            <span
                className="ml-auto inline-block w-2 h-2 rounded-full bg-amber-500"
                title="本地未提交"
            />
        );
    }
    if (sync_status === 'Modified') {
        return (
            <span
                className="ml-auto inline-block w-2 h-2 rounded-full bg-yellow-500"
                title="有未同步修改"
            />
        );
    }
    if (sync_status === 'PendingDelete') {
        return (
            <span
                className="ml-auto inline-block w-2 h-2 rounded-full bg-red-600"
                title="待删除"
            />
        );
    }
    // Synced 状态：根据 effective_pin 和 pin_satisfied 判断
    if (sync_status === 'Synced') {
        if (effective_pin === 'None') {
            // 无 pin 要求
            return (
                <span
                    className="ml-auto inline-block w-2 h-2 rounded-full bg-gray-500"
                    title="已入库（仅远端）"
                />
            );
        }
        if (pin_satisfied) {
            // pin 已满足
            return (
                <span
                    className="ml-auto inline-block w-2 h-2 rounded-full bg-green-500"
                    title={`已缓存（${effective_pin === 'Full' ? '完整' : '重采样'}）`}
                />
            );
        }
        // pin 未满足，内容待下载
        return (
            <span
                className="ml-auto inline-block w-2 h-2 rounded-full bg-blue-500"
                title="内容待下载"
            />
        );
    }
    return null;
}

function FolderIcon() {
    return (
        <svg className="w-16 h-16 text-yellow-500" fill="currentColor" viewBox="0 0 24 24">
            <path d="M10 4H4c-1.1 0-2 .9-2 2v12c0 1.1.9 2 2 2h16c1.1 0 2-.9 2-2V8c0-1.1-.9-2-2-2h-8l-2-2z" />
        </svg>
    );
}

function FileIcon() {
    return (
        <svg className="w-12 h-12 text-gray-600" fill="currentColor" viewBox="0 0 24 24">
            <path d="M14 2H6c-1.1 0-2 .9-2 2v16c0 1.1.9 2 2 2h12c1.1 0 2-.9 2-2V8l-6-6zm4 18H6V4h7v5h5v11z" />
        </svg>
    );
}

function VideoIcon() {
    return (
        <svg className="w-12 h-12 text-blue-500" fill="currentColor" viewBox="0 0 24 24">
            <path d="M8 5v14l11-7z" />
        </svg>
    );
}

function isImageMime(name: string): boolean {
    return /\.(jpe?g|png|gif|webp|bmp|avif|svg)$/i.test(name);
}

function isVideoMime(name: string): boolean {
    return /\.(mp4|webm|mkv|avi|mov)$/i.test(name);
}
