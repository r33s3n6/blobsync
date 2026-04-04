import { useEffect, useState } from 'react';
import type { ClientNode, NodeId, SortOrder } from '../types';
import { api } from '../api';

interface FolderGridProps {
    nodes: ClientNode[];
    onNodeClick: (node: ClientNode, index: number) => void;
    onSelect: (node: ClientNode) => void;
    selectedId: NodeId | null;
    sortOrder: SortOrder;
}

const loadedThumbnailSrc = new Set<string>();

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
                    <ThumbnailImage
                        key={`${thumbId}-${node.has_thumbnail}`}
                        src={imgUrl}
                        alt={node.name}
                        fallback={isFolder ? <FolderIcon /> : isVideo ? <VideoIcon /> : <FileIcon />}
                        offline={isFolder ? <FolderIcon dimmed /> : isVideo ? <OfflineIcon /> : <OfflineIcon />}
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
                    <div className="ml-auto flex items-center gap-0.5 flex-shrink-0">
                        <CacheTierLabel node={node} />
                        <PinIcon node={node} />
                        <SyncDot node={node} />
                    </div>
                </div>
            </div>
        </div>
    );
}

/** 本地缓存层级文字标签，仅对文件显示，与同步状态正交 */
function CacheTierLabel({ node }: { node: ClientNode }) {
    if (node.node_type !== 'File') return null;
    switch (node.content_tier) {
        case 'None':
            return <span className="text-xs text-gray-500 leading-none" title="本地无缓存（仅远端）">远端</span>;
        case 'Resampled':
            return <span className="text-xs text-sky-400 leading-none" title="本地有重采样版本">采样</span>;
        case 'Full':
            return <span className="text-xs text-emerald-400 leading-none" title="本地有原始文件">原始</span>;
        default:
            return null;
    }
}

/** pin 要求锁图标，仅在 effective_pin 非 None 时显示，颜色区分已满足/待下载 */
function PinIcon({ node }: { node: ClientNode }) {
    if (node.effective_pin === 'None') return null;
    const satisfied = node.pin_satisfied;
    const colorClass = satisfied
        ? (node.effective_pin === 'Full' ? 'text-violet-400' : 'text-sky-400')
        : 'text-orange-400';
    const tierLabel = node.effective_pin === 'Full' ? '原始' : '重采样';
    const title = `pin 要求: ${tierLabel}${satisfied ? '' : '（未满足，下载中）'}`;
    return (
        <svg
            xmlns="http://www.w3.org/2000/svg"
            viewBox="0 0 20 20"
            fill="currentColor"
            className={`w-3 h-3 ${colorClass} flex-shrink-0`}
        >
            <title>{title}</title>
            <path fillRule="evenodd" d="M10 1a4.5 4.5 0 0 0-4.5 4.5V9H5a2 2 0 0 0-2 2v6a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2v-6a2 2 0 0 0-2-2h-.5V5.5A4.5 4.5 0 0 0 10 1Zm3 8V5.5a3 3 0 1 0-6 0V9h6Z" clipRule="evenodd" />
        </svg>
    );
}

/** 同步脏状态圆点，仅 LocalOnly/Modified/PendingDelete 时显示 */
function SyncDot({ node }: { node: ClientNode }) {
    switch (node.sync_status) {
        case 'LocalOnly':
            return <span className="inline-block w-1.5 h-1.5 rounded-full bg-amber-500 flex-shrink-0" title="本地未提交" />;
        case 'Modified':
            return <span className="inline-block w-1.5 h-1.5 rounded-full bg-yellow-400 flex-shrink-0" title="有未同步修改" />;
        case 'PendingDelete':
            return <span className="inline-block w-1.5 h-1.5 rounded-full bg-red-600 flex-shrink-0" title="待删除" />;
        default:
            return null;
    }
}

/**
 * 缩略图组件，处理三种状态：
 * - 加载成功：显示图片
 * - 加载失败（服务端无图/404）：显示 fallback 占位图标
 * - 网络不通：显示 offline 占位（不同样式）
 *
 * 注意：不使用 loading="lazy" + display:none 组合——Chrome 的 lazy loading
 * 依赖 IntersectionObserver，display:none 的元素没有几何信息，永远不会被加载，
 * 导致 onLoad/onError 永远不触发。改为叠层方案：img 始终渲染，骨架/错误层覆盖在上面。
 */
function ThumbnailImage({
    src,
    alt,
    fallback,
    offline,
}: {
    src: string;
    alt: string;
    fallback: React.ReactNode;
    offline: React.ReactNode;
}) {
    const [state, setState] = useState<'loading' | 'ok' | 'error' | 'offline'>(() =>
        loadedThumbnailSrc.has(src) ? 'ok' : 'loading'
    );

    useEffect(() => {
        setState(loadedThumbnailSrc.has(src) ? 'ok' : 'loading');
    }, [src]);

    return (
        <div className="relative w-full h-full">
            {/* img 始终在 DOM 中，确保浏览器能触发 onLoad / onError */}
            <img
                src={src}
                alt={alt}
                className="w-full h-full object-cover"
                onLoad={() => {
                    loadedThumbnailSrc.add(src);
                    setState('ok');
                }}
                onError={() => setState(navigator.onLine ? 'error' : 'offline')}
            />
            {/* 骨架/错误层叠加在图片之上，加载完成后移除 */}
            {state === 'loading' && (
                <div className="absolute inset-0 bg-gray-800 animate-pulse" />
            )}
            {state === 'error' && (
                <div className="absolute inset-0 bg-gray-900 flex items-center justify-center">
                    {fallback}
                </div>
            )}
            {state === 'offline' && (
                <div className="absolute inset-0 bg-gray-900 flex items-center justify-center">
                    {offline}
                </div>
            )}
        </div>
    );
}

function FolderIcon({ dimmed }: { dimmed?: boolean }) {
    return (
        <svg
            className={`w-16 h-16 ${dimmed ? 'text-yellow-700' : 'text-yellow-500'}`}
            fill="currentColor"
            viewBox="0 0 24 24"
        >
            <path d="M10 4H4c-1.1 0-2 .9-2 2v12c0 1.1.9 2 2 2h16c1.1 0 2-.9 2-2V8c0-1.1-.9-2-2-2h-8l-2-2z" />
        </svg>
    );
}

function OfflineIcon() {
    return (
        <svg className="w-10 h-10 text-gray-600" fill="none" stroke="currentColor" strokeWidth={1.5} viewBox="0 0 24 24">
            <path strokeLinecap="round" strokeLinejoin="round"
                d="M3 3l18 18M10.585 10.586A2 2 0 0012 8m0 0a2 2 0 012 2m-2-2v.01M8.111 8.111A5 5 0 0112 7a5 5 0 015 5m-9.9-.9A9 9 0 0112 4a9 9 0 019 9" />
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
