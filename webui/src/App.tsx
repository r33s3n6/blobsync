import { useState, useEffect, useCallback, useRef } from "react";
import type { Node, SortOrder } from "./types";
import { api } from "./api";
import ImageViewer from "./components/ImageViewer";
import MetadataPanel from "./components/MetadataPanel";

function isImage(node: Node): boolean {
    if (!node.blob_id || node.node_type !== "File") return false;
    const ext = node.name.split(".").pop()?.toLowerCase() ?? "";
    return ["jpg", "jpeg", "png", "gif", "webp", "bmp", "avif", "tiff"].includes(ext);
}

function isVideo(node: Node): boolean {
    if (!node.blob_id || node.node_type !== "File") return false;
    const ext = node.name.split(".").pop()?.toLowerCase() ?? "";
    return ["mp4", "webm", "mkv", "avi", "mov"].includes(ext);
}

export default function App() {
    // 导航状态
    const [path, setPath] = useState<Node[]>([]); // 面包屑路径
    const [nodes, setNodes] = useState<Node[]>([]);
    const [loading, setLoading] = useState(true);

    // 查看/编辑状态
    const [viewerIndex, setViewerIndex] = useState<number | null>(null);
    const [editNode, setEditNode] = useState<Node | null>(null);

    // 搜索
    const [searchQuery, setSearchQuery] = useState("");
    const [searchResults, setSearchResults] = useState<Node[] | null>(null);

    // 对话框
    const [dialog, setDialog] = useState<string | null>(null);
    const [dialogInput, setDialogInput] = useState("");

    const fileInputRef = useRef<HTMLInputElement>(null);

    const currentFolder = path.length > 0 ? path[path.length - 1] : null;

    const loadNodes = useCallback(async () => {
        setLoading(true);
        try {
            const items = currentFolder
                ? await api.listChildren(currentFolder.id)
                : await api.listRoots();
            setNodes(items);
        } catch (e) {
            console.error("load nodes failed:", e);
        }
        setLoading(false);
    }, [currentFolder]);

    useEffect(() => {
        if (searchResults === null) {
            loadNodes();
        }
    }, [loadNodes, searchResults]);

    // 搜索
    const doSearch = async () => {
        if (!searchQuery.trim()) {
            setSearchResults(null);
            return;
        }
        setLoading(true);
        try {
            const results = await api.search({ q: searchQuery.trim() });
            setSearchResults(results);
            setNodes(results);
        } catch (e) {
            console.error("search failed:", e);
        }
        setLoading(false);
    };

    const clearSearch = () => {
        setSearchQuery("");
        setSearchResults(null);
    };

    // 导航
    const navigateInto = (node: Node) => {
        if (node.node_type !== "Folder") return;
        setSearchResults(null);
        setPath((p) => [...p, node]);
    };

    const navigateTo = (index: number) => {
        setSearchResults(null);
        setPath((p) => p.slice(0, index + 1));
    };

    const navigateHome = () => {
        setSearchResults(null);
        setPath([]);
    };

    // 点击节点
    const handleClick = (node: Node, index: number) => {
        if (node.node_type === "Folder") {
            navigateInto(node);
        } else if (isImage(node)) {
            setViewerIndex(index);
        }
    };

    // 创建文件夹
    const handleCreateFolder = async () => {
        if (!dialogInput.trim()) return;
        try {
            await api.createFolder(dialogInput.trim(), currentFolder?.id);
            setDialog(null);
            setDialogInput("");
            await loadNodes();
        } catch (e) {
            alert(`创建失败: ${e}`);
        }
    };

    // 上传文件
    const handleUpload = async (e: React.ChangeEvent<HTMLInputElement>) => {
        const files = e.target.files;
        if (!files || files.length === 0) return;
        try {
            await api.uploadFiles(files, currentFolder?.id);
            await loadNodes();
        } catch (err) {
            alert(`上传失败: ${err}`);
        }
        e.target.value = "";
    };

    // 导入目录
    const handleImport = async () => {
        if (!dialogInput.trim()) return;
        try {
            const result = await api.importDirectory(dialogInput.trim(), currentFolder?.id);
            setDialog(null);
            setDialogInput("");
            alert(
                `导入完成: ${result.folders_created} 个文件夹, ${result.files_created} 个文件`
            );
            await loadNodes();
        } catch (e) {
            alert(`导入失败: ${e}`);
        }
    };

    // 元数据更新回调
    const handleMetaUpdate = async (
        id: string,
        update: { name?: string; sort_order?: SortOrder; remark?: string | null; tags?: string[]; rating?: number | null }
    ) => {
        try {
            await api.updateNode(id, update);
            await loadNodes();
            // 刷新 editNode
            const fresh = await api.getNode(id);
            setEditNode(fresh);
        } catch (e) {
            alert(`更新失败: ${e}`);
        }
    };

    const handleDelete = async (id: string) => {
        if (!confirm("确定删除？")) return;
        try {
            await api.deleteNode(id);
            setEditNode(null);
            await loadNodes();
        } catch (e) {
            alert(`删除失败: ${e}`);
        }
    };

    // 图片列表（给 viewer 用）
    const imageNodes = nodes.filter(isImage);
    const viewerImageIndex =
        viewerIndex !== null
            ? imageNodes.findIndex((n) => n.id === nodes[viewerIndex]?.id)
            : -1;

    return (
        <div className="app">
            {/* 工具栏 */}
            <div className="toolbar">
                <input
                    type="text"
                    placeholder="搜索名称..."
                    value={searchQuery}
                    onChange={(e) => setSearchQuery(e.target.value)}
                    onKeyDown={(e) => e.key === "Enter" && doSearch()}
                />
                <button onClick={doSearch}>搜索</button>
                {searchResults && <button onClick={clearSearch}>清除</button>}
                <button
                    onClick={() => {
                        setDialog("folder");
                        setDialogInput("");
                    }}
                >
                    新建文件夹
                </button>
                <button onClick={() => fileInputRef.current?.click()}>上传</button>
                <button
                    onClick={() => {
                        setDialog("import");
                        setDialogInput("");
                    }}
                >
                    导入
                </button>
                <input
                    ref={fileInputRef}
                    type="file"
                    multiple
                    style={{ display: "none" }}
                    onChange={handleUpload}
                />
            </div>

            {/* 面包屑 */}
            <div className="breadcrumb">
                <span onClick={navigateHome}>首页</span>
                {path.map((node, i) => (
                    <span key={node.id}>
                        <span className="sep"> / </span>
                        <span
                            className={i === path.length - 1 ? "current" : ""}
                            onClick={() => i < path.length - 1 && navigateTo(i)}
                        >
                            {node.name}
                        </span>
                    </span>
                ))}
                {searchResults && (
                    <span>
                        <span className="sep"> / </span>
                        <span className="current">搜索结果</span>
                    </span>
                )}
            </div>

            {/* 内容区 */}
            <div className="content">
                {loading ? (
                    <div className="empty">加载中...</div>
                ) : nodes.length === 0 ? (
                    <div className="empty">
                        <div>空文件夹</div>
                        <div style={{ marginTop: 8, fontSize: 12 }}>
                            上传文件或导入目录来开始
                        </div>
                    </div>
                ) : (
                    <div className="grid">
                        {nodes.map((node, i) => (
                            <div
                                key={node.id}
                                className="card"
                                onClick={() => handleClick(node, i)}
                                onContextMenu={(e) => {
                                    e.preventDefault();
                                    setEditNode(node);
                                }}
                            >
                                <div className="card-thumb">
                                    {node.node_type === "Folder" ? (
                                        <span className="folder-icon">📁</span>
                                    ) : isImage(node) && node.blob_id ? (
                                        <img
                                            src={api.blobUrl(node.blob_id)}
                                            alt={node.name}
                                            loading="lazy"
                                        />
                                    ) : isVideo(node) ? (
                                        <span className="folder-icon">🎬</span>
                                    ) : (
                                        <span className="folder-icon">📄</span>
                                    )}
                                </div>
                                {node.rating && (
                                    <span className="rating-badge">
                                        {"★".repeat(node.rating)}
                                    </span>
                                )}
                                <div className="card-info">
                                    <div className="card-name" title={node.name}>
                                        {node.name}
                                    </div>
                                    <div className="card-meta">
                                        {node.tags.length > 0 && (
                                            <span>{node.tags.join(", ")}</span>
                                        )}
                                    </div>
                                </div>
                            </div>
                        ))}
                    </div>
                )}
            </div>

            {/* 图片浏览器 */}
            {viewerIndex !== null && viewerImageIndex >= 0 && (
                <ImageViewer
                    images={imageNodes}
                    initialIndex={viewerImageIndex}
                    onClose={() => setViewerIndex(null)}
                    onRate={async (id, rating) => {
                        await api.updateNode(id, { rating });
                        await loadNodes();
                    }}
                    onDelete={async (id) => {
                        await api.deleteNode(id);
                        setViewerIndex(null);
                        await loadNodes();
                    }}
                />
            )}

            {/* 元数据面板 */}
            {editNode && (
                <MetadataPanel
                    node={editNode}
                    onUpdate={handleMetaUpdate}
                    onDelete={handleDelete}
                    onClose={() => setEditNode(null)}
                />
            )}

            {/* 对话框 */}
            {dialog && (
                <div className="dialog-overlay" onClick={() => setDialog(null)}>
                    <div className="dialog" onClick={(e) => e.stopPropagation()}>
                        <h3>{dialog === "folder" ? "新建文件夹" : "导入目录"}</h3>
                        <input
                            autoFocus
                            placeholder={
                                dialog === "folder" ? "文件夹名称" : "服务端目录绝对路径"
                            }
                            value={dialogInput}
                            onChange={(e) => setDialogInput(e.target.value)}
                            onKeyDown={(e) => {
                                if (e.key === "Enter") {
                                    dialog === "folder" ? handleCreateFolder() : handleImport();
                                }
                            }}
                        />
                        <div className="dialog-buttons">
                            <button onClick={() => setDialog(null)}>取消</button>
                            <button
                                onClick={
                                    dialog === "folder" ? handleCreateFolder : handleImport
                                }
                            >
                                确定
                            </button>
                        </div>
                    </div>
                </div>
            )}
        </div>
    );
}
