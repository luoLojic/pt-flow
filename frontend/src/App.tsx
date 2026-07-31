import { lazy, Suspense, useCallback, useEffect, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { Alert, Button, Drawer, Form, Input, Layout, Menu, Result, Skeleton, Space, Typography } from 'antd'
import { HardDrive, KeyRound, LayoutDashboard, ListFilter, LogOut, Menu as MenuIcon, RadioTower, Search, Settings, SlidersHorizontal, X } from 'lucide-react'
import { ApiError, api } from './api'

const AccountPage = lazy(() => import('./pages/AccountPage'))
const DashboardPage = lazy(() => import('./pages/DashboardPage'))
const DeletionPoliciesPage = lazy(() => import('./pages/DeletionPoliciesPage'))
const DownloadersPage = lazy(() => import('./pages/DownloadersPage'))
const RulesPage = lazy(() => import('./pages/RulesPage'))
const SettingsPage = lazy(() => import('./pages/SettingsPage'))
const SitesPage = lazy(() => import('./pages/SitesPage'))
const TorrentSearchPage = lazy(() => import('./pages/TorrentSearchPage'))

const { Header, Sider, Content } = Layout
const { Title, Text } = Typography

const navigation = [
  { key: '/', icon: <LayoutDashboard size={17} />, label: '仪表盘' },
  { key: '/sites', icon: <RadioTower size={17} />, label: '站点账号' },
  { key: '/search', icon: <Search size={17} />, label: '种子检索' },
  { key: '/downloaders', icon: <HardDrive size={17} />, label: '下载器' },
  { key: '/rules', icon: <ListFilter size={17} />, label: '自动下载' },
  { key: '/deletion-policies', icon: <SlidersHorizontal size={17} />, label: '删除策略' },
  { key: '/settings', icon: <Settings size={17} />, label: '系统设置' },
  { key: '/account', icon: <KeyRound size={17} />, label: '管理员' },
]
const validPaths = new Set(navigation.map((item) => item.key))

function normalizePath(path: string) {
  return path !== '/' && path.endsWith('/') ? path.slice(0, -1) : path
}

type Navigate = (path: string, replace?: boolean) => void

function LoginPage({ navigate }: { navigate: Navigate }) {
  const queryClient = useQueryClient()
  const [errorMessage, setErrorMessage] = useState<string>()
  const login = useMutation({
    mutationFn: ({ username, password }: { username: string; password: string }) => api.login(username, password),
    onSuccess: (account) => {
      queryClient.setQueryData(['me'], account)
      navigate('/', true)
    },
    onError: (error: ApiError) => setErrorMessage(error.message),
  })

  return (
    <main className="login-shell">
      <section className="login-panel" aria-labelledby="login-title">
        <div className="product-mark">PF</div>
        <Title id="login-title" level={1}>pt-flow</Title>
        <Text type="secondary">PT 自动选种与空间管理</Text>
        <Form layout="vertical" requiredMark={false} className="login-form" onFinish={(values) => {
          setErrorMessage(undefined)
          login.mutate(values)
        }}>
          {errorMessage && <Alert type="error" showIcon message={errorMessage} />}
          <Form.Item name="username" label="管理员账号" initialValue="admin" rules={[{ required: true }]}>
            <Input autoComplete="username" size="large" />
          </Form.Item>
          <Form.Item name="password" label="密码" rules={[{ required: true, message: '请输入密码' }]}>
            <Input.Password autoComplete="current-password" size="large" />
          </Form.Item>
          <Button type="primary" htmlType="submit" size="large" block loading={login.isPending}>登录</Button>
        </Form>
      </section>
    </main>
  )
}

function ProtectedApp({ path, navigate }: { path: string; navigate: Navigate }) {
  const queryClient = useQueryClient()
  const [mobileMenuOpen, setMobileMenuOpen] = useState(false)
  const account = useQuery({ queryKey: ['me'], queryFn: api.me })
  const logout = useMutation({
    mutationFn: api.logout,
    onSuccess: () => {
      queryClient.clear()
      navigate('/login', true)
    },
  })

  useEffect(() => {
    if (account.error instanceof ApiError && account.error.status === 401) {
      navigate('/login', true)
    }
  }, [account.error, navigate])

  if (account.isLoading) return <div className="loading"><Skeleton active /></div>
  if (account.error instanceof ApiError && account.error.status === 401) return null
  if (account.isError) return <Result status="500" title="无法读取登录状态" />

  const menu = (
    <Menu
      mode="inline"
      selectedKeys={[path]}
      items={navigation}
      onClick={({ key }) => {
        navigate(key)
        setMobileMenuOpen(false)
      }}
    />
  )

  return (
    <Layout className="app-shell">
      <Sider className="app-sider" width={218} breakpoint="lg" collapsedWidth={0} trigger={null}>
        <div className="brand-lockup"><span>PF</span><strong>pt-flow</strong></div>
        <nav aria-label="主导航">{menu}</nav>
      </Sider>
      <Layout>
        <Header className="app-header">
          <Button className="mobile-menu-button" type="text" icon={<MenuIcon size={20} />} aria-label="打开菜单" onClick={() => setMobileMenuOpen(true)} />
          <div className="header-spacer" />
          <Space>
            <Text className="admin-name">admin</Text>
            <Button type="text" className="logout-button" icon={<LogOut size={16} />} onClick={() => logout.mutate()} loading={logout.isPending}>退出</Button>
          </Space>
        </Header>
        <Content className="app-content">
          <Suspense fallback={<div className="content-loading"><Skeleton active /></div>}>
            {path === '/sites' ? <SitesPage />
              : path === '/search' ? <TorrentSearchPage />
                : path === '/downloaders' ? <DownloadersPage />
                  : path === '/rules' ? <RulesPage />
                    : path === '/deletion-policies' ? <DeletionPoliciesPage />
                      : path === '/settings' ? <SettingsPage />
                        : path === '/account' ? <AccountPage />
                          : <DashboardPage account={account.data!} />}
          </Suspense>
        </Content>
      </Layout>
      <Drawer
        className="mobile-nav"
        placement="left"
        width={276}
        open={mobileMenuOpen}
        onClose={() => setMobileMenuOpen(false)}
        title={<div className="drawer-brand"><span>PF</span><strong>pt-flow</strong></div>}
        closeIcon={<X size={18} />}
      >
        {menu}
      </Drawer>
    </Layout>
  )
}

export default function App() {
  const initialPath = normalizePath(window.location.pathname)
  const [path, setPath] = useState(initialPath === '/login' || validPaths.has(initialPath) ? initialPath : '/')
  const navigate = useCallback<Navigate>((nextPath, replace = false) => {
    const normalized = normalizePath(nextPath)
    if (replace) window.history.replaceState(null, '', normalized)
    else window.history.pushState(null, '', normalized)
    setPath(normalized)
  }, [])

  useEffect(() => {
    if (path !== initialPath) window.history.replaceState(null, '', path)
    const onPopState = () => {
      const nextPath = normalizePath(window.location.pathname)
      setPath(nextPath === '/login' || validPaths.has(nextPath) ? nextPath : '/')
    }
    window.addEventListener('popstate', onPopState)
    return () => window.removeEventListener('popstate', onPopState)
  }, [])

  return path === '/login'
    ? <LoginPage navigate={navigate} />
    : <ProtectedApp path={path} navigate={navigate} />
}
